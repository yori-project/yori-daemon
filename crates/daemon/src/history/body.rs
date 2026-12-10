//! A history file's body under the versioning flow: its header (the
//! session's name) and its entries, each a record, read and written only
//! through the keeping helpers, as Yori's own [`HistoryEntry`]. The file's
//! layout around them, its magic, file major and each part's length, is
//! [`super::on_disk`]'s.
//!
//! An entry is never encoded again once written: a rewrite copies the
//! bytes each was read as, so one this build doesn't understand
//! ([`Entry::NotUnderstood`]) is kept whole, and so are the fields a later
//! release added to one it does. The header's `required` holds every
//! feature its entries require.

mod from_wire;
mod to_wire;

use std::collections::BTreeSet;
use std::sync::LazyLock;

use crate::file_body::{file_body, file_record};
use crate::wire::yori::files::m1 as wire;
use prost::Message as _;
use yori_proto::HistoryEntry;
use yori_proto::keeping::{Body, FileBody, FileKind, FileRecord, Kept, Lies, NotRead, Record, Step, WrittenRecord};

/// The schemas of a history file's header and entries, read once. This
/// build knows no feature of a history file.
struct Schemas {
    header: FileBody<wire::HistoryHeader>,
    entry: FileRecord<wire::HistoryEntry>,
}

static SCHEMAS: LazyLock<Schemas> = LazyLock::new(|| Schemas { header: file_body(), entry: file_record() });

/// A history file's kind, as its schema names it.
pub(super) fn kind() -> String {
    SCHEMAS.header.kind().into()
}

/// A history file as it lies on disk, at `path` in the histories' folder:
/// its magic and number, then its header, length-prefixed, the records
/// after it.
pub(super) fn file_kind(
    reads: std::ops::RangeInclusive<u32>,
    first_major: u32,
    (path, magic): (&'static [Step], &'static [u8; 8]),
) -> FileKind {
    let lies = Lies::Magic { folder: super::on_disk::dir, path, magic, body: Body::Prefixed };
    SCHEMAS.header.file_kind(reads, first_major, lies)
}

/// Read the schemas now, as the history is made, rather than as a session
/// records its first entry: that entry is often a terminal's start, which
/// is recorded between its program starting and its listing, and reading
/// the schemas takes milliseconds.
pub(super) fn read_schemas() {
    LazyLock::force(&SCHEMAS);
}

/// The header a history file was read with: a rewrite of the file writes
/// back what this build doesn't understand of it.
#[derive(Debug, Clone)]
pub(super) struct KeptHeader(Kept<wire::HistoryHeader>);

impl KeptHeader {
    /// The features the header said its file requires: an entry needing
    /// any other can't be appended to the file as it is.
    pub(super) fn required(&self) -> &BTreeSet<String> {
        self.0.required()
    }
}

/// An entry read: what it says, when this build understands it, else
/// only its number and time, which place it among the others; its bytes
/// are copied and it is never acted on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Entry {
    Understood(HistoryEntry),
    NotUnderstood { number: u64, at: u64 },
}

impl Entry {
    pub(super) fn number(&self) -> u64 {
        match self {
            Entry::Understood(entry) => entry.number,
            Entry::NotUnderstood { number, .. } => *number,
        }
    }

    pub(super) fn at(&self) -> u64 {
        match self {
            Entry::Understood(entry) => entry.at,
            Entry::NotUnderstood { at, .. } => *at,
        }
    }

    /// What it says, when this build understands it.
    pub(super) fn understood(&self) -> Option<&HistoryEntry> {
        match self {
            Entry::Understood(entry) => Some(entry),
            Entry::NotUnderstood { .. } => None,
        }
    }
}

/// An entry's bytes as read: the entry, the features they require, and,
/// for one whose bytes decode but say what Yori can't hold (a person's
/// fingerprint of the wrong length, a role unset), why, in words: it is
/// kept as not understood.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ReadEntry {
    pub(super) entry: Entry,
    pub(super) required: BTreeSet<String>,
    pub(super) refused: Option<String>,
}

/// A header's bytes as the session's name, and what a rewrite carries. A
/// header requiring a feature this build lacks is refused before
/// anything else of it is read.
pub(super) fn read_header(bytes: &[u8]) -> Result<(String, KeptHeader), NotRead> {
    let (header, kept) = SCHEMAS.header.read(bytes)?;
    Ok((header.name, KeptHeader(kept)))
}

/// A new file's header, for a session called `name`, whose entries
/// require `required`.
pub(super) fn new_header(name: &str, required: &BTreeSet<String>) -> Vec<u8> {
    let header = wire::HistoryHeader { name: name.to_string(), ..Default::default() };
    // The header holds no list, so nothing it writes can collide.
    SCHEMAS.header.write_new_requiring(&header, required).expect("a header holds no list")
}

/// The header `kept` was read as, written again for a session called
/// `name` whose entries require `required`, with what this build doesn't
/// understand of it.
pub(super) fn rewrite_header(kept: &KeptHeader, name: &str, required: &BTreeSet<String>) -> Vec<u8> {
    let header = wire::HistoryHeader { name: name.to_string(), ..Default::default() };
    // The header holds no list, so nothing it writes can collide or
    // replace what it kept.
    kept.0.write_requiring(&header, required).expect("a header holds no list").bytes
}

/// An entry's bytes, as this build reads them. Only bytes that don't
/// decode are refused: an entry this build can't understand, or whose
/// content Yori can't hold, is placed by its number and time.
pub(super) fn read_entry(bytes: &[u8]) -> Result<ReadEntry, NotRead> {
    let required = SCHEMAS.entry.required(bytes)?;
    let (entry, refused) = match SCHEMAS.entry.read(bytes)? {
        Record::Understood(entry) => {
            let placed = placed(&entry);
            match from_wire::entry(entry) {
                Ok(entry) => (Entry::Understood(entry), None),
                Err(why) => (placed, Some(why)),
            }
        }
        Record::NotUnderstood(bytes) => {
            let entry = wire::HistoryEntry::decode(bytes.as_slice()).map_err(|e| NotRead::Malformed(e.to_string()))?;
            (placed(&entry), None)
        }
    };
    Ok(ReadEntry { entry, required, refused })
}

/// `entry` by its number and time alone, its fields 1 and 2.
fn placed(entry: &wire::HistoryEntry) -> Entry {
    Entry::NotUnderstood { number: entry.number, at: entry.at }
}

/// `entry`'s bytes, written once and never encoded again, and the
/// features they require, which its file's header must hold.
pub(super) fn write_entry(entry: &HistoryEntry) -> WrittenRecord {
    SCHEMAS.entry.write(&to_wire::entry(entry))
}

#[cfg(test)]
mod tests;
