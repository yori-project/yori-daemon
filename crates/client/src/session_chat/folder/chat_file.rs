//! A kind of file of the chat folder as bytes: its own magic and its file
//! major, then its body, Protocol Buffers read and written only through the
//! keeping helpers, so what a later release of the file major wrote that
//! this one doesn't understand is written back by the next rewrite, and a
//! file of a newer major, or one needing a feature this release lacks, is
//! left alone and never written.
//!
//! A file in legacy's format 1 is read by its kind's legacy reader
//! ([`crate::legacy::to_wire`]) and written at once in this release's
//! file major, under the folder's lock, so before the client answers
//! anyone. The rewrite replaces the file whole, so a conversion cut short
//! leaves the legacy file, read again next time.

use crate::file_body::file_body;
use crate::session_chat::events::{ChatFileKind, Failure};
use crate::session_chat::folder::chat_folder::{self, Locked, MAX_FILE};
use prost::{Message, Name};
use std::path::Path;
use std::sync::LazyLock;
use yori_net::file_format::{FileFormat, NotThisFormat};
use yori_proto::keeping::{Body, FileBody, FileKind, Kept, Lies, NotRead, NotUnderstood, Rewritten, Step};

/// The file major of the chat folder's files this release writes: the
/// next after legacy's format 1, so a 0.1.1 build leaves them alone and
/// this release never takes a legacy body for its own.
pub(crate) const FILE_MAJOR: u32 = 2;

/// A kind of file of the chat folder: its header, its body's schema, and
/// how its body becomes Yori's own type `T` and back.
pub(crate) struct ChatFile<T, W> {
    kind: ChatFileKind,
    format: FileFormat,
    body: LazyLock<FileBody<W>>,
    /// A legacy body, format 1's, as this release's message.
    legacy: fn(&[u8]) -> Result<W, String>,
    /// The message as Yori's own value, checked: why it isn't one.
    own: fn(W) -> Result<T, String>,
    /// The value as this release's message.
    wire: fn(&T) -> W,
}

/// A file of a kind, opened.
pub(crate) enum Opened<T, W> {
    Missing,
    Loaded(Loaded<T, W>),
    /// A later release's (a newer file major, or a feature this release
    /// lacks), and why, in words: left alone, never written.
    LeftAlone(String),
    /// It isn't such a file, or its values aren't, and why, in words.
    Damaged(String),
}

/// A file read: its value, and what it had that this release doesn't
/// understand, which the file's next rewrite carries.
pub(crate) struct Loaded<T, W> {
    pub(crate) value: T,
    pub(crate) kept: Kept<W>,
}

impl<T, W: Message + Name + Default> ChatFile<T, W> {
    /// The kind `kind`, whose files start with `magic`, `what` they are in
    /// words.
    pub(crate) const fn new(
        (kind, magic, what): (ChatFileKind, &'static [u8; 8], &'static str),
        legacy: fn(&[u8]) -> Result<W, String>,
        own: fn(W) -> Result<T, String>,
        wire: fn(&T) -> W,
    ) -> ChatFile<T, W> {
        let format = FileFormat { magic, writes: FILE_MAJOR, reads: crate::legacy::FORMAT..=FILE_MAJOR, what };
        ChatFile { kind, format, body: LazyLock::new(file_body), legacy, own, wire }
    }

    /// The kind as it lies on disk: at `path` in the chat folder, each
    /// file starting with its magic.
    pub(crate) fn file_kind(&self, path: &'static [Step]) -> FileKind {
        let lies = Lies::Magic { folder: chat_folder::folder, path, magic: self.format.magic, body: Body::Whole };
        self.body.file_kind(self.format.reads.clone(), FILE_MAJOR, lies)
    }

    /// What the files are, in words.
    pub(crate) fn what(&self) -> &'static str {
        self.format.what
    }

    /// The file `name` of the folder. One in legacy's format is written in
    /// this release's file major before it is given.
    pub(crate) fn open(&self, locked: &Locked, name: &Path) -> Result<Opened<T, W>, Failure> {
        let Some(bytes) = locked.read(name)? else { return Ok(Opened::Missing) };
        let framed = match self.format.unframe(&bytes) {
            Ok(framed) => framed,
            Err(not) => return Ok(not_this_format(not)),
        };
        if framed.format == crate::legacy::FORMAT {
            return self.convert(locked, name, framed.body);
        }
        let (message, kept) = match self.body.read(framed.body) {
            Ok(read) => read,
            Err(not) => return Ok(not_read(self.body.kind(), not)),
        };
        Ok(match (self.own)(message) {
            Ok(value) => Opened::Loaded(Loaded { value, kept }),
            Err(why) => Opened::Damaged(format!("{}: {why}", self.body.kind())),
        })
    }

    /// Why the file `name` is left alone, when it is a later release's;
    /// none when it is missing, legacy's, this release's or damaged, which
    /// a new file may replace. Nothing is converted.
    pub(crate) fn left_alone(&self, locked: &Locked, name: &Path) -> Result<Option<String>, Failure> {
        let Some(bytes) = locked.read(name)? else { return Ok(None) };
        let framed = match self.format.unframe(&bytes) {
            Ok(framed) if framed.format != crate::legacy::FORMAT => framed,
            Ok(_) | Err(NotThisFormat::Unreadable(_)) => return Ok(None),
            Err(NotThisFormat::Newer(major)) => return Ok(Some(newer_major(major))),
        };
        Ok(match self.body.read(framed.body) {
            Err(NotRead::NeedsFeatures(needs)) => Some(format!("{}: {needs}", self.body.kind())),
            Ok(_) | Err(NotRead::Malformed(_)) => None,
        })
    }

    /// Writes `value` as the file `name`, whole or not at all, carrying
    /// what `kept` holds (what the file had when it was read) or, as a new
    /// file, nothing. Gives what the file carries now: what was just
    /// written, so what this release let go of never comes back. What it
    /// replaced of a later release's is noted on `locked`, for the step to
    /// tell.
    pub(crate) fn save(
        &self,
        locked: &Locked,
        name: &Path,
        value: &T,
        kept: Option<&Kept<W>>,
    ) -> Result<Kept<W>, Failure> {
        let encoded = self.encode(value, kept);
        let Encoded { file, carried, replaced } =
            encoded.map_err(|why| Failure::Folder(format!("{} can't be written: {why}", self.what())))?;
        locked.write(name, &file)?;
        if !replaced.is_empty() {
            locked.note_replaced(self.kind, replaced);
        }
        Ok(carried)
    }

    /// The legacy body `body` of the file `name`, as Yori's own value,
    /// written at once in this release's file major. One that isn't such a
    /// body, or that this file major can't hold (two items with one key),
    /// is damaged, and left as it is.
    fn convert(&self, locked: &Locked, name: &Path, body: &[u8]) -> Result<Opened<T, W>, Failure> {
        let converted =
            (self.legacy)(body).and_then(self.own).and_then(|value| Ok((self.encode(&value, None)?, value)));
        let (encoded, value) = match converted {
            Ok(converted) => converted,
            Err(why) => {
                return Ok(Opened::Damaged(format!("{} in format {}: {why}", self.what(), crate::legacy::FORMAT)));
            }
        };
        locked.write(name, &encoded.file)?;
        Ok(Opened::Loaded(Loaded { value, kept: encoded.carried }))
    }

    /// `value`'s whole file, carrying what `kept` holds, and what that file
    /// carries; why there is none, in words. Never more than is read back.
    fn encode(&self, value: &T, kept: Option<&Kept<W>>) -> Result<Encoded<W>, String> {
        let message = (self.wire)(value);
        let written = match kept {
            Some(kept) => kept.write(&message),
            None => self.body.write_new(&message).map(|bytes| Rewritten { bytes, replaced: Vec::new() }),
        };
        let Rewritten { bytes, replaced } = written.map_err(|e| e.to_string())?;
        let (_, carried) = self.body.read(&bytes).map_err(|e| e.to_string())?;
        let file = self.format.frame(&bytes);
        if file.len() as u64 > MAX_FILE {
            return Err(format!("it would be {} bytes, more than the {MAX_FILE} read back", file.len()));
        }
        Ok(Encoded { file, carried, replaced })
    }
}

/// A file encoded: its bytes, what they carry that this release doesn't
/// understand, and each item kept whole an item this release wrote
/// replaced.
struct Encoded<W> {
    file: Vec<u8>,
    carried: Kept<W>,
    replaced: Vec<NotUnderstood>,
}

fn not_this_format<T, W>(not: NotThisFormat) -> Opened<T, W> {
    match not {
        NotThisFormat::Newer(major) => Opened::LeftAlone(newer_major(major)),
        NotThisFormat::Unreadable(why) => Opened::Damaged(why),
    }
}

fn newer_major(major: u32) -> String {
    format!("it is in file major {major}, newer than this release reads ({FILE_MAJOR})")
}

fn not_read<T, W>(kind: &str, not: NotRead) -> Opened<T, W> {
    match not {
        NotRead::NeedsFeatures(needs) => Opened::LeftAlone(format!("{kind}: {needs}")),
        malformed @ NotRead::Malformed(_) => Opened::Damaged(format!("{kind}: {malformed}")),
    }
}
