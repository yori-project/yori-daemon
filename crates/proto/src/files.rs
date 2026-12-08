//! Files a request reads, writes or lists, and the stamps that say they are unchanged.

use anyhow::Result;
use serde::{Deserialize, Serialize};

/// The most of a file a read sends; a bigger file is cut there.
pub const MAX_READ: u64 = 8 << 20;

/// The biggest file a write or an edit makes.
pub const MAX_WRITE: u64 = 8 << 20;

/// The biggest file a put sends.
pub const MAX_PUT: u64 = 64 << 20;

/// The longest path a file request may name, in bytes.
pub const MAX_PATH: usize = 4096;

/// The longest name a put may give a file, in bytes.
pub const MAX_NAME: usize = 255;

/// The most entries a folder's listing holds; a bigger folder is cut there.
pub const MAX_LISTED: usize = 10_000;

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

impl std::fmt::Display for Stamp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (m, c) = (self.modified, self.changed);
        write!(f, "{}@{}.{:09}@{}@{}.{:09}", self.size, m.secs, m.nanos, self.inode, c.secs, c.nanos)
    }
}

impl std::str::FromStr for Stamp {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Stamp> {
        let bad = || {
            anyhow::anyhow!("a stamp is <size>@<mtime>@<inode>@<ctime>, as `yori file read --json` shows it, not {s:?}")
        };
        let time = |t: &str| -> Result<Modified> {
            let (secs, nanos) = t.split_once('.').ok_or_else(bad)?;
            let nanos: u32 = nanos.parse().map_err(|_| bad())?;
            if nanos >= 1_000_000_000 {
                return Err(bad());
            }
            Ok(Modified { secs: secs.parse().map_err(|_| bad())?, nanos })
        };
        let parts: Vec<&str> = s.split('@').collect();
        let [size, modified, inode, changed] = parts.as_slice() else { return Err(bad()) };
        Ok(Stamp {
            size: size.parse().map_err(|_| bad())?,
            modified: time(modified)?,
            inode: inode.parse().map_err(|_| bad())?,
            changed: time(changed)?,
        })
    }
}

/// A file as the daemon found it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileInfo {
    /// Its absolute path, symlinks followed.
    pub path: String,
    pub size: u64,
    pub modified: Modified,
    /// Its permission bits (`0o644`).
    pub mode: u32,
    /// Which file it is on its file system.
    pub inode: u64,
    /// When its inode last changed (ctime).
    pub changed: Modified,
}

impl FileInfo {
    /// Its stamp, for a later write's `unchanged`.
    pub fn stamp(&self) -> Stamp {
        Stamp { size: self.size, modified: self.modified, inode: self.inode, changed: self.changed }
    }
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
    /// Anything else: a device, a socket, a symlink that leads nowhere.
    Other,
}

/// One entry in a `Listing`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Its name (one that isn't UTF-8 is shown with U+FFFD in place of what
    /// isn't).
    pub name: String,
    pub kind: EntryKind,
    /// The size of what it is (of what a symlink leads to).
    pub size: u64,
    /// It is a symlink.
    pub link: bool,
}
