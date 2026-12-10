//! A state file under the versioning flow. Its header, a big-endian
//! `u32`, is its **file major**, the first after legacy's state formats,
//! and its body is Protocol Buffers, read and rewritten only through the
//! keeping helpers: what a later release of the major wrote that this one
//! doesn't understand is written back, and a file of a newer major, or one
//! needing a feature this release lacks, is left alone and never written.
//! A number up to legacy's last state format is read by the kind's legacy
//! reader, and written in the file major before the daemon answers anyone.

use super::{read_state, write_atomic};
use anyhow::{Context as _, Result, bail};
use prost::{Message, Name};
use std::path::{Path, PathBuf};
use yori_proto::keeping::{FileBody, FileKind, Kept, Lies, NotRead, NotUnderstood, Rewritten};
use yori_proto::{FileLeftAlone, LeftAlone};

/// The file major of every state file this release writes: the next number
/// after legacy's last state format, so a 0.1.1 build sees a newer format
/// and leaves the file alone, and this release never takes one of legacy's
/// bodies for its own.
pub const FILE_MAJOR: u32 = 16;

/// The last state format legacy (0.1.1) wrote: every number up to it is
/// legacy's.
pub(super) const LAST_LEGACY_FORMAT: u32 = 15;

/// The first number a state file's header says that is legacy's: every
/// number up to [`LAST_LEGACY_FORMAT`] is read as one of legacy's formats.
pub(super) const FIRST_LEGACY_FORMAT: u32 = 0;

/// A kind of state file as it lies on disk (`at` lists its files): read
/// from legacy's format `oldest` through the file major.
pub(super) fn state_kind<W: Message + Name + Default>(
    body: &FileBody<W>,
    oldest: u32,
    at: fn(&Path) -> std::io::Result<Vec<PathBuf>>,
) -> FileKind {
    body.file_kind(oldest..=FILE_MAJOR, LAST_LEGACY_FORMAT + 1, Lies::Bare { at })
}

/// What a daemon found in one of its state files.
#[derive(Debug)]
pub enum Loaded<T, K> {
    /// There is none.
    None,
    /// Read: its value, and what it had that this release doesn't
    /// understand, which its next write carries (`kept`; nothing for one
    /// of legacy's formats, which the daemon writes in its file major
    /// before it answers anyone).
    Read { value: T, kept: K },
    /// Left as it is and never written: a newer file major, or a feature
    /// this release lacks.
    LeftAlone(FileLeftAlone),
}

impl<T, K> Loaded<T, K> {
    /// The value read, if the file was: none when there is no file or it
    /// was left alone.
    pub fn value(self) -> Option<T> {
        match self {
            Loaded::Read { value, .. } => Some(value),
            Loaded::None | Loaded::LeftAlone(_) => None,
        }
    }
}

/// A state file's body as its header says it is, read.
pub(super) enum Found<W> {
    /// In legacy's format `number`: the body after the header, for the
    /// kind's legacy reader.
    Legacy(u32, Vec<u8>),
    /// In this file major: read, with what wasn't understood kept.
    Read(W, Kept<W>),
    /// Not for this release: why.
    LeftAlone(FileLeftAlone),
}

/// The state file at `path`, at most `max` bytes, read as `body` says
/// (none if there is no file). A body that doesn't decode is an error.
pub(super) fn read_file<W: Message + Name + Default>(
    path: &Path,
    max: u64,
    body: &FileBody<W>,
) -> Result<Option<Found<W>>> {
    let Some((number, rest)) = read_state(path, max)? else { return Ok(None) };
    if (FIRST_LEGACY_FORMAT..=LAST_LEGACY_FORMAT).contains(&number) {
        return Ok(Some(Found::Legacy(number, rest)));
    }
    let left_alone = |why| Ok(Some(Found::LeftAlone(FileLeftAlone { kind: body.kind().into(), why })));
    if number > FILE_MAJOR {
        return left_alone(LeftAlone::NewerMajor(number));
    }
    match body.read(&rest) {
        Ok((value, kept)) => Ok(Some(Found::Read(value, kept))),
        Err(NotRead::NeedsFeatures(needs)) => left_alone(LeftAlone::Lacks(needs.lacking)),
        Err(malformed) => Err(malformed).with_context(|| format!("decoding {}", path.display())),
    }
}

/// The number at the start of the state file at `path`, read alone (none
/// if there is no file).
pub(super) fn read_number(path: &Path) -> Result<Option<u32>> {
    use std::io::Read as _;
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let mut number = [0; 4];
    file.read_exact(&mut number).with_context(|| format!("reading the number of {}", path.display()))?;
    Ok(Some(u32::from_be_bytes(number)))
}

/// Write `value` to `path` in the file major, with what `kept` holds
/// carried in (a new file when it holds nothing): never more than `max`
/// bytes, so a file written is always read back. Once written, `kept` is
/// what the file now holds, so the next write carries only that: an item
/// removed and then added again at its key comes back as written, with
/// nothing of what it held before. Returns each item kept whole that an
/// item of `value` at its key replaced, for the daemon to say.
pub(super) fn write_file<W: Message + Name + Default>(
    path: &Path,
    max: u64,
    body: &FileBody<W>,
    kept: &mut Option<Kept<W>>,
    value: &W,
) -> Result<Vec<NotUnderstood>> {
    let written = match kept {
        Some(kept) => kept.write(value),
        None => body.write_new(value).map(|bytes| Rewritten { bytes, replaced: Vec::new() }),
    };
    let Rewritten { bytes: written, replaced } = written.with_context(|| format!("writing {}", path.display()))?;
    let mut bytes = FILE_MAJOR.to_be_bytes().to_vec();
    bytes.extend(&written);
    if bytes.len() as u64 > max {
        bail!("{} would be {} bytes, more than the {max} a daemon reads", path.display(), bytes.len());
    }
    let now = match kept {
        Some(_) => Some(body.read(&written).with_context(|| format!("reading back {}", path.display()))?.1),
        None => None,
    };
    write_atomic(path, &bytes)?;
    *kept = now;
    Ok(replaced)
}

/// How many items `kept` holds whole: a later release's, never acted on.
pub(super) fn not_understood<W: Message>(kept: Option<&Kept<W>>) -> usize {
    kept.map_or(0, |kept| kept.not_understood().len())
}
