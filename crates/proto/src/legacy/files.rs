//! Files a request reads, writes or lists, and the stamps that say they are unchanged.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use serde::{Deserialize, Serialize};

/// When a file was last modified (or its inode changed): seconds and
/// nanoseconds since the Unix epoch (negative seconds before it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Modified {
    pub secs: i64,
    pub nanos: u32,
}

/// A file as it was seen, for "only if unchanged since":
/// its size, when it was modified, which file it is (its inode) and when
/// its inode last changed, so a file replaced by another of the same size
/// and time is a change too. Written
/// `<size>@<mtime>@<inode>@<ctime>` (`120@1730800000.000000123@4242@1730800000.000000456`),
/// as `yori file read --json` shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub size: u64,
    pub modified: Modified,
    pub inode: u64,
    pub changed: Modified,
}

/// A file as the daemon found it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileInfo {
    pub path: String,
    pub size: u64,
    pub modified: Modified,
    pub mode: u32,
    pub inode: u64,
    pub changed: Modified,
}

/// One replacement in an `EditFile`: `old`, which must occur exactly once,
/// becomes `new`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replace {
    pub old: String,
    pub new: String,
}

/// What a folder's entry is, symlinks followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EntryKind {
    File,
    Folder,
    Other,
}

/// One entry in a `Listing`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    pub link: bool,
}
