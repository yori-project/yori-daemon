//! Owner-only filesystem mutations (`file-ops`, major 1 only): creating
//! files and folders, no-clobber rename/move, and symlink-safe deletion.

use crate::{FileInfo, MAX_READ};

/// The most a read of a whole file (`max_bytes` 0) sends of one that was
/// `size` bytes when it was opened: that many, so one still being written
/// to ends too. A file that says no size (`/proc` has some) is read to
/// its end, at most [`MAX_READ`] of it.
pub fn whole_file_most(size: u64) -> u64 {
    if size == 0 { MAX_READ } else { size }
}

/// What a daemon is asked about filesystem mutations ([`crate::ClientMsg::FileOp`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileOpAsk {
    /// Create an empty regular file exclusively at `path`.
    CreateFile { id: u64, path: String },
    /// Create a folder at `path` (`parents` mirrors `mkdir -p`).
    CreateFolder { id: u64, path: String, parents: bool },
    /// Rename or move `from` to `to` without overwriting an existing entry.
    RenamePath { id: u64, from: String, to: String },
    /// Delete `path` without following a trailing symlink.
    DeletePath { id: u64, path: String, recursive: bool },
    /// Read at most `max_bytes` of `path`; 0 reads the whole file, as big as
    /// it was when opened ([`whole_file_most`]).
    ReadFile { id: u64, path: String, max_bytes: u64 },
    /// Write `size` bytes to a brand-new file at `path` (refuses if it exists).
    WriteFileNew { id: u64, path: String, size: u64 },
}

impl FileOpAsk {
    /// The request's id.
    pub fn id(&self) -> u64 {
        match self {
            FileOpAsk::CreateFile { id, .. }
            | FileOpAsk::CreateFolder { id, .. }
            | FileOpAsk::RenamePath { id, .. }
            | FileOpAsk::DeletePath { id, .. }
            | FileOpAsk::ReadFile { id, .. }
            | FileOpAsk::WriteFileNew { id, .. } => *id,
        }
    }
}

/// What a daemon answers for filesystem mutations ([`crate::ServerMsg::FileOp`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileOpTold {
    /// The newly created file (`CreateFile`).
    CreatedFile { id: u64, file: FileInfo },
    /// The newly created folder's resolved path (`CreateFolder`).
    CreatedFolder { id: u64, path: String },
    /// The renamed entry's resolved path (`RenamePath`).
    RenamedPath { id: u64, path: String },
}

impl FileOpTold {
    /// The id of the request it answers.
    pub fn id(&self) -> u64 {
        match self {
            FileOpTold::CreatedFile { id, .. }
            | FileOpTold::CreatedFolder { id, .. }
            | FileOpTold::RenamedPath { id, .. } => *id,
        }
    }
}
