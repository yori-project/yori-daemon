//! One entry as a history keeps it: what it says, the bytes its file
//! holds it as, which every write of the file copies as they are, and the
//! features those bytes require, which its file's header must hold.

use super::body::{self, Entry, ReadEntry};
use std::collections::BTreeSet;
use yori_proto::HistoryEntry;
use yori_proto::keeping::WrittenRecord;

/// How many bytes say an entry's length on disk, before it.
pub(super) const LENGTH_BYTES: usize = 4;

/// An entry, its bytes on disk (its length apart) and the features they
/// require. An entry never changes once written but for a typing entry's
/// count, whose minute this daemon has open: that one is written again
/// whole.
#[derive(Debug, Clone)]
pub(super) struct Stored {
    pub(super) entry: Entry,
    pub(super) bytes: Vec<u8>,
    pub(super) required: BTreeSet<String>,
}

impl Stored {
    /// An entry this daemon decided, encoded once.
    pub(super) fn new(entry: HistoryEntry) -> Stored {
        let written = body::write_entry(&entry);
        Stored::written(entry, written)
    }

    /// An entry this daemon decided, as it was `written`.
    pub(super) fn written(entry: HistoryEntry, written: WrittenRecord) -> Stored {
        Stored { entry: Entry::Understood(entry), bytes: written.bytes, required: written.required }
    }

    /// An entry read from `bytes`, as `read`.
    pub(super) fn read(bytes: &[u8], read: ReadEntry) -> Stored {
        Stored { entry: read.entry, bytes: bytes.to_vec(), required: read.required }
    }

    pub(super) fn number(&self) -> u64 {
        self.entry.number()
    }

    pub(super) fn at(&self) -> u64 {
        self.entry.at()
    }

    /// What it says, when this build understands it: one it doesn't is
    /// kept, and never shown or acted on.
    pub(super) fn understood(&self) -> Option<&HistoryEntry> {
        self.entry.understood()
    }

    /// What it takes on disk, its length included.
    pub(super) fn size(&self) -> usize {
        LENGTH_BYTES + self.bytes.len()
    }

    /// It as its file holds it: its length (a big-endian `u32`), then it.
    pub(super) fn framed(&self) -> Vec<u8> {
        framed(&self.bytes)
    }
}

/// Every feature `entries` require: what their file's header holds when
/// it is written whole.
pub(super) fn required_by<'a>(entries: impl IntoIterator<Item = &'a Stored>) -> BTreeSet<String> {
    entries.into_iter().flat_map(|e| e.required.iter().cloned()).collect()
}

/// `part` of a history file as the file holds it: its length (a
/// big-endian `u32`), then it.
pub(super) fn framed(part: &[u8]) -> Vec<u8> {
    let mut bytes = u32::try_from(part.len()).unwrap_or(u32::MAX).to_be_bytes().to_vec();
    bytes.extend(part);
    bytes
}
