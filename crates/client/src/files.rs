//! A machine's folders and files, read and written through its daemon: what
//! [`crate::Client::list_folder`], [`crate::Client::read_file`] and
//! [`crate::Client::write_file`] give. Only
//! an Owner of the machine may (the daemon decides, D18): anyone else is
//! refused, in its words. Nothing at the path is [`Error::NotThere`], as the
//! daemon tells it where it lists `not-there`; never read from words.

use crate::{Client, Error};
use bytes::Bytes;
use std::path::PathBuf;

/// The most entries a listing has (`cut` past it).
pub const MAX_LISTED: usize = yori_proto::MAX_LISTED;
/// The most bytes a read gives (`cut` past it).
pub const MAX_READ: u64 = yori_proto::MAX_READ;
/// The most bytes a write takes.
pub const MAX_WRITE: u64 = yori_proto::MAX_WRITE;

/// What a folder's entry is, symlinks followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntryKind {
    /// A file.
    File,
    /// A folder.
    Folder,
    /// Anything else: a device, a socket, a symlink that leads nowhere.
    Other,
}

/// One entry of a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its name (one that isn't UTF-8 has U+FFFD in place of what isn't).
    pub name: String,
    /// What it is.
    pub kind: EntryKind,
    /// The size of what it is (of what a symlink leads to).
    pub size: u64,
    /// It is a symlink.
    pub link: bool,
}

/// A folder's entries, as its machine's daemon listed them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// The folder, as resolved there (absolute, symlinks followed).
    pub folder: PathBuf,
    /// Every entry, hidden ones too, by name: at most [`MAX_LISTED`].
    pub entries: Vec<Entry>,
    /// It had more than [`MAX_LISTED`].
    pub cut: bool,
}

/// A file as it was seen: its size, modification time, inode and inode
/// change time (product.md, **Stamp**). Two reads with the same stamp read
/// the same file, unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stamp {
    pub(crate) size: u64,
    pub(crate) modified: (i64, u32),
    pub(crate) inode: u64,
    pub(crate) changed: (i64, u32),
}

impl std::fmt::Display for Stamp {
    /// `<size>@<mtime>@<inode>@<ctime>`, each time `<secs>.<nanos>`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (m, mn) = self.modified;
        let (c, cn) = self.changed;
        write!(f, "{}@{m}.{mn:09}@{}@{c}.{cn:09}", self.size, self.inode)
    }
}

/// A file read whole, or its first [`MAX_READ`] bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    /// Its path there, as resolved (absolute, symlinks followed).
    pub path: PathBuf,
    /// Its whole size.
    pub size: u64,
    /// As it was when read.
    pub stamp: Stamp,
    /// Its bytes: all of them, or the first [`MAX_READ`].
    pub bytes: Bytes,
    /// It had more than [`MAX_READ`].
    pub cut: bool,
}

/// A file written atomically on its machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    /// Its path there, as resolved (absolute, symlinks followed).
    pub path: PathBuf,
    /// Its size, in bytes.
    pub size: u64,
    /// Its stamp as written.
    pub stamp: Stamp,
}

/// A stamp of its own for tests elsewhere (`n` its size and inode).
#[doc(hidden)]
pub fn test_stamp(n: u64) -> Stamp {
    Stamp { size: n, modified: (0, 0), inode: n, changed: (0, 0) }
}

impl Client {
    /// List the folder at `path` on this client's machine (absolute, or
    /// relative to its daemon's home; empty for home itself): every entry,
    /// hidden ones too, by name, at most [`MAX_LISTED`]. Only an Owner of the
    /// machine may: the daemon refuses anyone else, in its words. Nothing
    /// there is [`Error::NotThere`] from a daemon that says so as a value.
    pub async fn list_folder(&self, path: impl Into<PathBuf>) -> Result<Listing, Error> {
        let (core, path) = (self.core.clone(), path.into());
        self.runtime.run(async move { core.list_folder(&path).await }).await?
    }

    /// Read the file at `path` on this client's machine: all of it, or its
    /// first [`MAX_READ`] bytes (`cut`), with its stamp. A folder, a FIFO, a
    /// device or a socket is refused at once, as is anyone but an Owner of the
    /// machine. Nothing there is [`Error::NotThere`] from a daemon that says
    /// so as a value.
    pub async fn read_file(&self, path: impl Into<PathBuf>) -> Result<File, Error> {
        let (core, path) = (self.core.clone(), path.into());
        self.runtime.run(async move { core.read_file(&path).await }).await?
    }

    /// Write `bytes` (at most [`MAX_WRITE`]) to `path` on this client's machine
    /// atomically (temporary file, flushed, renamed over it, keeping its mode).
    /// When `unchanged` is given, the daemon refuses if the file changed since
    /// that stamp. Only an Owner of the machine may.
    pub async fn write_file(
        &self,
        path: impl Into<PathBuf>,
        bytes: impl Into<Bytes>,
        unchanged: Option<Stamp>,
    ) -> Result<Written, Error> {
        let (core, path, bytes) = (self.core.clone(), path.into(), bytes.into());
        self.runtime.run(async move { core.write_file(&path, bytes, unchanged).await }).await?
    }
}
