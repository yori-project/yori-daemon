//! Files on this machine, for its Owner and for putting a
//! file next to a terminal. Everything here blocks: callers run it
//! off the async threads.
//!
//! **Paths** are checked and resolved here, in the daemon, never by a
//! client: at most [`MAX_PATH`] bytes, no NUL; absolute, or relative to
//! the user's home. Symlinks are followed (a read reads what a link leads
//! to; a write replaces the file it leads to, leaving the link as it is),
//! and `..` means what the file system says it means: the Owner of the
//! machine may name any path the user can reach, so nothing is fenced in.
//! Every answer carries the path as resolved.
//!
//! **Writes are atomic:** the bytes go to a temporary file in the same
//! folder (`.<name>.yori-<random>`, 0600 until done), which is flushed to
//! disk, given the mode (an existing file's, or 0644 for a new one), and
//! renamed over the file; then the folder is flushed. A write that fails
//! or is cancelled removes its temporary file, and the file is as it was.
//! "Only if unchanged since" (a [`Stamp`]: size, mtime, inode and ctime)
//! is checked when the write begins and again just before the rename.
//! Since the new file replaces the old one, the old one's other hard links
//! keep the old bytes and its extended attributes (and ACLs) aren't kept;
//! so a file of another user's, which the rename would make this user's,
//! and a read-only file are refused, each saying so.
//!
//! **A new file, a folder, a rename and a delete** (`file-ops`) act on an
//! entry's name in its folder as opened: symlinks on the way there are
//! followed once, the entry itself never is, and nothing is replaced. A
//! delete is for good, and never removes a home (the user's or the
//! daemon's) nor a folder one is in.
//!
//! Files are opened `O_NONBLOCK` and checked to be regular files before a
//! byte is read, so a FIFO or a device never holds a request up.
//!
//! **Put** writes into `<base>/yori-<uid>/put/<terminal id>/` (`base`:
//! `YORI_PUT_BASE` if set, else the daemon's `XDG_RUNTIME_DIR` when it is
//! set and private, else its `TMPDIR`, else `/tmp`), under a name that is
//! a plain file name (no control characters); one already there is kept,
//! and the new file takes the next free name (`shot.png`, `shot-2.png`).
//! The base must be this user's or root's, and nobody else may write to it
//! unless it is sticky, so no one else can rename what is in it. Below it,
//! everything is done through file descriptors, never by a path twice:
//! each folder is made (`mkdirat`, 0700) and opened as itself (`openat`
//! with `O_DIRECTORY|O_NOFOLLOW`), checked with `fstat` to be this user's,
//! and made private with `fchmod`; the file is made in the folder as
//! opened (`O_CREAT|O_EXCL|O_NOFOLLOW`) and linked to its name there
//! (`linkat`). The terminal's folder is removed with the terminal the same
//! way (`unlinkat` in each folder as opened), making nothing, and only
//! once each folder on the way is a folder of this user's that nobody else
//! may write to. So a path renamed or swapped for a symlink meanwhile
//! leads a put, or a removal, nowhere else.

mod guard;
mod ops;
mod put;
mod remove_tree;
mod target;
mod temp_file;
mod write;

use anyhow::{Result, bail};
pub use ops::{
    AlreadyExists, Homes, NotEmpty, create_file, create_folder, create_folder_and_parents, delete_path, rename_path,
};
pub use put::{begin_put, check_name, put_base, put_folder, remove_put_folder};
use rustix::fs;
use std::fs::{File, Metadata};
use std::io::{ErrorKind, Read as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
pub use write::{Upload, begin_new, begin_write, edit, finish};
use yori_proto::{Entry, EntryKind, FileInfo, MAX_LISTED, MAX_PATH, Modified, Stamp};

/// The mode a file a write makes gets (an existing file keeps its own).
const NEW_FILE_MODE: u32 = 0o644;

/// The path `path` names: absolute, or relative to `home`. Checked first:
/// not empty, at most [`MAX_PATH`] bytes, no NUL.
pub fn resolve(path: &str, home: &Path) -> Result<PathBuf> {
    if path.is_empty() {
        bail!("no path was given");
    }
    if path.len() > MAX_PATH {
        bail!("the path is longer than {MAX_PATH} bytes");
    }
    if path.contains('\0') {
        bail!("a path can't hold a NUL byte");
    }
    let path = Path::new(path);
    Ok(if path.is_absolute() { path.to_path_buf() } else { home.join(path) })
}

/// The folder `path` names (as [`resolve`] reads it), with every symlink
/// followed: what a pin keeps. Refused if it isn't a
/// folder, or its real path isn't UTF-8 or is longer than [`MAX_PATH`].
pub fn folder(path: &str, home: &Path) -> Result<String> {
    let path = resolve(path, home)?;
    let found = real(&path)?;
    if !found.is_dir() {
        bail!("{} isn't a folder", found.display());
    }
    let Some(text) = found.to_str() else { bail!("{} isn't valid UTF-8", found.display()) };
    if text.len() > MAX_PATH {
        bail!("{} is longer than {MAX_PATH} bytes", found.display());
    }
    Ok(text.to_string())
}

/// Nothing is at `path`: the system found no file or folder there. Its
/// words are what every request that meets it says; a listing and a read
/// tell it as a value too, to a client that reads one.
#[derive(Debug)]
pub struct NotThere {
    pub path: PathBuf,
}

impl std::fmt::Display for NotThere {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "there is nothing at {}", self.path.display())
    }
}

impl std::error::Error for NotThere {}

/// An error about `path`, in plain words: nothing there is [`NotThere`].
fn io_error(e: std::io::Error, path: &Path) -> anyhow::Error {
    let p = path.display();
    match e.kind() {
        ErrorKind::NotFound => NotThere { path: path.to_path_buf() }.into(),
        ErrorKind::PermissionDenied => anyhow::anyhow!("{p}: permission denied"),
        ErrorKind::NotADirectory => anyhow::anyhow!("{p}: a part of it isn't a folder"),
        ErrorKind::IsADirectory => anyhow::anyhow!("{p} is a folder"),
        _ => anyhow::anyhow!("{p}: {}", lower(&e.to_string())),
    }
}

fn lower(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(first) => first.to_lowercase().chain(c).collect(),
        None => String::new(),
    }
}

/// `path` with every symlink followed and `..` resolved.
fn real(path: &Path) -> Result<PathBuf> {
    std::fs::canonicalize(path).map_err(|e| io_error(e, path))
}

fn modified(meta: &Metadata) -> Modified {
    Modified { secs: meta.mtime(), nanos: u32::try_from(meta.mtime_nsec()).unwrap_or(0) }
}

fn changed(meta: &Metadata) -> Modified {
    Modified { secs: meta.ctime(), nanos: u32::try_from(meta.ctime_nsec()).unwrap_or(0) }
}

/// What a file is now, as the answers say it.
pub fn info(path: &Path, meta: &Metadata) -> FileInfo {
    FileInfo {
        path: path.to_string_lossy().into_owned(),
        size: meta.len(),
        modified: modified(meta),
        mode: meta.permissions().mode() & 0o7777,
        inode: meta.ino(),
        changed: changed(meta),
    }
}

fn stamp(meta: &Metadata) -> Stamp {
    Stamp { size: meta.len(), modified: modified(meta), inode: meta.ino(), changed: changed(meta) }
}

/// Open the regular file at `path` for reading: `O_NONBLOCK`, so a FIFO
/// (or a device) is refused at once instead of waiting for a writer, and
/// checked to be a file before anything is read. A folder says to list it.
fn open_file(path: &Path) -> Result<(File, Metadata)> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| io_error(e, path))?;
    let meta = file.metadata().map_err(|e| io_error(e, path))?;
    if meta.is_dir() {
        bail!("{} is a folder: list it instead", path.display());
    }
    if !meta.is_file() {
        bail!("{} isn't a regular file (a FIFO, a device or a socket): it isn't read", path.display());
    }
    Ok((file, meta))
}

/// Refuse unless the file at `path` is still as `unchanged` says.
fn still(path: &Path, unchanged: Option<Stamp>) -> Result<()> {
    let Some(was) = unchanged else { return Ok(()) };
    match std::fs::metadata(path) {
        Ok(meta) if stamp(&meta) == was => Ok(()),
        Ok(meta) => bail!("{} changed since it was read (it was {was}, it is {} now)", path.display(), stamp(&meta)),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            bail!("{} changed since it was read: there is nothing there now", path.display())
        }
        Err(e) => Err(io_error(e, path)),
    }
}

/// Open the file at `path` (resolved against `home`) to read it: the open
/// file and what it is. A folder, or anything but a file, is refused.
pub fn open_read(path: &str, home: &Path) -> Result<(File, FileInfo)> {
    let path = real(&resolve(path, home)?)?;
    let (file, meta) = open_file(&path)?;
    Ok((file, info(&path, &meta)))
}

/// The folder at `path`: its path as resolved, its entries by name (hidden
/// ones too, at most [`MAX_LISTED`]) and whether it had more.
pub fn list(path: &str, home: &Path) -> Result<(String, Vec<Entry>, bool)> {
    let folder = real(&resolve(path, home)?)?;
    let meta = std::fs::metadata(&folder).map_err(|e| io_error(e, &folder))?;
    if !meta.is_dir() {
        bail!("{} isn't a folder", folder.display());
    }
    let mut entries = Vec::new();
    let mut cut = false;
    for entry in std::fs::read_dir(&folder).map_err(|e| io_error(e, &folder))? {
        let Ok(entry) = entry else { continue };
        if entries.len() == MAX_LISTED {
            cut = true;
            break;
        }
        let link = entry.file_type().is_ok_and(|t| t.is_symlink());
        // What it is, a symlink followed: one that leads nowhere is Other.
        let (kind, size) = match std::fs::metadata(entry.path()) {
            Ok(m) if m.is_dir() => (EntryKind::Folder, m.len()),
            Ok(m) if m.is_file() => (EntryKind::File, m.len()),
            Ok(m) => (EntryKind::Other, m.len()),
            Err(_) => (EntryKind::Other, 0),
        };
        entries.push(Entry { name: entry.file_name().to_string_lossy().into_owned(), kind, size, link });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok((folder.to_string_lossy().into_owned(), entries, cut))
}

/// A `stat`'s permission and type bits, as a `u32` wherever `mode_t` is
/// narrower.
#[allow(clippy::useless_conversion)] // `mode_t` is `u16` on macOS, `u32` on Linux.
fn mode_of(st: &fs::Stat) -> u32 {
    u32::from(st.st_mode)
}

fn uid() -> u32 {
    // SAFETY: geteuid can't fail and has no memory effects.
    unsafe { libc::geteuid() }
}

fn random_hex() -> String {
    let mut bytes = [0u8; 6];
    if File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).is_err() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        bytes.copy_from_slice(&nanos.as_nanos().to_le_bytes()[..6]);
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests;
