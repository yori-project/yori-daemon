//! The history files on disk: where they are, their header and their
//! length-prefixed parts, each file written whole, and read back with a
//! torn last entry cut off. A file of a legacy format is read by
//! [`super::legacy`].

use super::body::{self, KeptHeader};
use super::stored::{LENGTH_BYTES, Stored, framed, required_by};
use super::{FORMAT, SessionLog, cut, legacy};
use anyhow::{Context as _, anyhow, bail};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use yori_net::file_format::{FileFormat, NotThisFormat};
use yori_proto::keeping::{NeedsFeatures, NotRead, Step};
use yori_proto::{HistoryEntry, LeftAlone};

/// What a history file starts with (`yorihist`, then its format): this
/// build writes [`FORMAT`] and reads every format a released build wrote;
/// a later release's is left as it is.
pub(super) const FILE_FORMAT: FileFormat =
    FileFormat { magic: b"yorihist", writes: FORMAT, reads: legacy::OLDEST..=FORMAT, what: "a session history" };

/// The history files as they lie on disk: a session's own and its typing
/// entries', never one set aside.
pub(crate) fn file_kind() -> yori_proto::keeping::FileKind {
    const FILES: &[Step] = &[Step::Each(|name| session_of(name).is_some() || typing_of(name).is_some())];
    body::file_kind(FILE_FORMAT.reads, legacy::NEWEST + 1, (FILES, FILE_FORMAT.magic))
}

/// The session whose history file is called `name`.
pub(super) fn session_of(name: &str) -> Option<u64> {
    name.strip_suffix(".log").and_then(|id| u64::from_str_radix(id, 16).ok())
}

/// The session whose typing entries' file is called `name`.
pub(super) fn typing_of(name: &str) -> Option<u64> {
    name.strip_suffix(TYPING_SUFFIX).and_then(|id| u64::from_str_radix(id, 16).ok())
}

/// The longest one part (the header, or an entry) may be on disk, 64 KiB:
/// a rule of the history's file major, so anything claiming more is
/// damage.
const MAX_PART: usize = 64 << 10;

/// The most of a session's name a file's header keeps, in bytes.
pub(super) const MAX_NAME: usize = 256;

/// The folder of a home's histories.
pub fn dir(home: &Path) -> PathBuf {
    home.join("state").join("history")
}

/// Session `id`'s history file in `dir`.
pub(super) fn file(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id:016x}.log"))
}

/// Session `id`'s typing entries' file in `dir`.
pub(super) fn typing_file(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id:016x}{TYPING_SUFFIX}"))
}

/// How a typing entries' file's name ends, after its session's id.
pub(super) const TYPING_SUFFIX: &str = ".typing.log";

/// `log`'s whole file: its header (its session's name, set once, and what
/// this build doesn't understand of the one it read), then every entry as
/// its bytes were read or written.
pub(super) fn whole_file(log: &SessionLog) -> Vec<u8> {
    file_bytes(&log.name, log.header.as_ref(), &log.entries)
}

/// `log`'s typing entries' whole file, in the same format (`None`: it has
/// none, so none).
pub(super) fn typing_whole(log: &SessionLog) -> Option<Vec<u8>> {
    (!log.typing.is_empty()).then(|| file_bytes(&log.name, log.typing_header.as_ref(), &log.typing))
}

/// A file of `entries`, for a session called `name`, its header written
/// again from `kept` where it was read, requiring what the entries do.
fn file_bytes(name: &str, kept: Option<&KeptHeader>, entries: &VecDeque<Stored>) -> Vec<u8> {
    let name = cut(name.to_string(), MAX_NAME);
    let required = required_by(entries);
    let header = match kept {
        Some(kept) => body::rewrite_header(kept, &name, &required),
        None => body::new_header(&name, &required),
    };
    let mut bytes = FILE_FORMAT.frame(&framed(&header));
    for e in entries {
        bytes.extend(e.framed());
    }
    bytes
}

/// What a history file holds: its session's name, the header it was read
/// with (none from a legacy format), its entries, whether its last was
/// torn (a crash while it was written: cut off), and whether it is in an
/// older format: either way it is written whole again. `refused` names
/// each entry kept unseen because what it says is one Yori can't hold,
/// and why, for the log.
pub(super) struct Read {
    pub(super) name: String,
    pub(super) header: Option<KeptHeader>,
    pub(super) entries: Vec<Stored>,
    pub(super) torn: bool,
    pub(super) older: bool,
    pub(super) refused: Vec<(u64, String)>,
}

/// Why a history file isn't read.
#[derive(Debug)]
pub(super) enum Unread {
    /// It is left as it is, never written over nor deleted.
    Left(Left),
    /// It isn't a history this build can read.
    Damaged(anyhow::Error),
}

/// Why a history file is left as it is.
#[derive(Debug)]
pub(super) enum Left {
    /// A later release wrote it, in this format.
    Newer(u32),
    /// It requires features this build lacks.
    NeedsFeatures(NeedsFeatures),
}

impl Left {
    /// Why, as a daemon's status says it.
    pub(super) fn why(&self) -> LeftAlone {
        match self {
            Left::Newer(format) => LeftAlone::NewerMajor(*format),
            Left::NeedsFeatures(needs) => LeftAlone::Lacks(needs.lacking.clone()),
        }
    }
}

impl std::fmt::Display for Left {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Left::Newer(format) => write!(f, "is a later release's (file major {format})"),
            Left::NeedsFeatures(needs) => write!(f, "needs features this release lacks ({})", needs.lacking.join(", ")),
        }
    }
}

/// The history file at `path`, its body read by the format it says.
pub(super) fn read_file(path: &Path) -> Result<Read, Unread> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display())).map_err(Unread::Damaged)?;
    let framed = FILE_FORMAT.unframe(&bytes).map_err(|not| match not {
        NotThisFormat::Newer(format) => Unread::Left(Left::Newer(format)),
        NotThisFormat::Unreadable(why) => Unread::Damaged(anyhow!(why)),
    })?;
    if framed.format != FORMAT {
        return legacy::read_body(framed.format, framed.body).map_err(Unread::Damaged);
    }
    read_body(framed.body)
}

/// What a history file of [`FORMAT`] holds after its first bytes: its
/// header, then its entries, each one this build doesn't understand kept
/// as its bytes. Only bytes that don't decode are damage.
fn read_body(bytes: &[u8]) -> Result<Read, Unread> {
    let (header, rest) = header_part(bytes).map_err(Unread::Damaged)?;
    let (name, kept) = body::read_header(header).map_err(unread)?;
    if name.len() > MAX_NAME {
        return Err(Unread::Damaged(anyhow!("its session's name is {} bytes", name.len())));
    }
    let (parts, torn) = parts(rest).map_err(Unread::Damaged)?;
    let mut entries = Vec::with_capacity(parts.len());
    let mut refused = Vec::new();
    for part in parts {
        let read = body::read_entry(part).map_err(unread)?;
        if let Some(why) = &read.refused {
            refused.push((read.entry.number(), why.clone()));
        }
        entries.push(Stored::read(part, read));
    }
    in_order(&entries).map_err(Unread::Damaged)?;
    Ok(Read { name, header: Some(kept), entries, torn, older: false, refused })
}

fn unread(not: NotRead) -> Unread {
    match not {
        NotRead::NeedsFeatures(needs) => Unread::Left(Left::NeedsFeatures(needs)),
        NotRead::Malformed(why) => Unread::Damaged(anyhow!("{why}")),
    }
}

/// A file's header, its first part, and what follows it: a file that
/// ends inside its header is damaged, not torn.
fn header_part(body: &[u8]) -> anyhow::Result<(&[u8], &[u8])> {
    let Some((len, after)) = body.split_first_chunk::<LENGTH_BYTES>() else { bail!("it ends in its header") };
    let len = u32::from_be_bytes(*len) as usize;
    if len > MAX_PART {
        bail!("its header claims {len} bytes");
    }
    if after.len() < len {
        bail!("it ends in its header");
    }
    Ok(after.split_at(len))
}

/// The length-prefixed parts of `rest`, in order, and whether the last
/// was torn (cut off).
pub(super) fn parts(mut rest: &[u8]) -> anyhow::Result<(Vec<&[u8]>, bool)> {
    let mut parts = Vec::new();
    while !rest.is_empty() {
        let Some((len, after)) = rest.split_first_chunk::<LENGTH_BYTES>() else { return Ok((parts, true)) };
        let len = u32::from_be_bytes(*len) as usize;
        if len > MAX_PART {
            bail!("an entry claims {len} bytes");
        }
        if after.len() < len {
            return Ok((parts, true));
        }
        let (part, after) = after.split_at(len);
        parts.push(part);
        rest = after;
    }
    Ok((parts, false))
}

/// A file's entries are numbered in order, each past the one before it.
pub(super) fn in_order(entries: &[Stored]) -> anyhow::Result<()> {
    let ordered = entries.windows(2).all(|pair| pair[0].number() < pair[1].number());
    if !ordered || entries.last().is_some_and(|e| e.number() == u64::MAX) {
        bail!("its entries are out of order");
    }
    Ok(())
}

/// Every history kept in `home`, as a starting daemon would read it: each
/// session's id, name and the entries this build understands (any file
/// that can't be read left out). For tests and tools; a daemon keeps its
/// own in memory.
pub fn read_all(home: &Path) -> Vec<(u64, String, Vec<HistoryEntry>)> {
    let Ok(entries) = std::fs::read_dir(dir(home)) else { return Vec::new() };
    let mut all: Vec<(u64, String, Vec<HistoryEntry>)> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let id = session_of(&name)?;
            let mut read = read_file(&e.path()).ok()?;
            // Its typing entries, in their places by number.
            if let Ok(typing) = read_file(&typing_file(&dir(home), id)) {
                read.entries.extend(typing.entries);
                read.entries.sort_by_key(Stored::number);
            }
            Some((id, read.name, read.entries.iter().filter_map(Stored::understood).cloned().collect()))
        })
        .collect();
    all.sort_by_key(|(id, _, _)| *id);
    all
}
