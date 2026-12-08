//! Every file operation of the chat relay, behind one interface ("How the relay
//! writes"): writing a file and syncing it, renaming, linking, syncing a
//! folder, making one, removing, reading and listing. The real one is
//! [`OnDisk`]; the relay's tests give it one that records each operation and
//! its sync and can fail any of them, so the order of the writes, and what a
//! power loss can leave of them, are checked.
//!
//! Nothing here decides anything: the order and the syncs are the
//! store's ([`super::store`]).

use std::io::{Read as _, Write as _};
use std::path::Path;

/// What reading a file found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Read {
    Bytes(Vec<u8>),
    /// There is no such file.
    Missing,
    /// It is there and couldn't be read now (an I/O error), and why: it
    /// may read again, so it is left as it is.
    Unreadable(String),
    /// What stands there isn't a file that can be (a symbolic link, a
    /// folder, a file longer than any written there), and why.
    NoFile(String),
}

/// One entry of a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub name: String,
    pub is_dir: bool,
}

/// The chat relay's file operations.
pub(crate) trait Disk: Send + Sync {
    /// A new file at `path` (0600), holding `bytes`, in place of any file
    /// there, and what was written reaching the disk, synced through the
    /// handle that wrote it. A failure may leave the file written and not
    /// synced.
    fn write_synced(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()>;

    /// `from` is named `to` from now on, in place of a file or empty
    /// folder there: lasting once their folders are synced.
    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()>;

    /// `to` names the file `from` names too, unless something has that
    /// name already (`AlreadyExists`): lasting once its folder is synced.
    fn link(&self, from: &Path, to: &Path) -> std::io::Result<()>;

    /// The names in the folder `dir`, and what each was renamed from or
    /// removed, reach the disk.
    fn sync_dir(&self, dir: &Path) -> std::io::Result<()>;

    /// A new folder at `dir` (0700): not synced.
    fn make_dir(&self, dir: &Path) -> std::io::Result<()>;

    /// The file or folder at `path` is gone, with everything in it: not
    /// synced. One that isn't there is `NotFound`.
    fn remove(&self, path: &Path) -> std::io::Result<()>;

    /// The file at `path`, if it is one of at most `most` bytes.
    fn read(&self, path: &Path, most: u64) -> Read;

    /// What the folder `dir` holds, in no order. One that isn't there is
    /// `NotFound`.
    fn list(&self, dir: &Path) -> std::io::Result<Vec<Entry>>;
}

/// The disk itself.
pub(crate) struct OnDisk;

impl Disk for OnDisk {
    fn write_synced(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)?;
        file.write_all(bytes)?;
        crate::platform::sync::to_disk(&file)
    }

    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        std::fs::rename(from, to)
    }

    fn link(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        std::fs::hard_link(from, to)
    }

    fn sync_dir(&self, dir: &Path) -> std::io::Result<()> {
        crate::platform::sync::to_disk(&std::fs::File::open(dir)?)
    }

    fn make_dir(&self, dir: &Path) -> std::io::Result<()> {
        use std::os::unix::fs::DirBuilderExt as _;
        std::fs::DirBuilder::new().mode(0o700).create(dir)
    }

    fn remove(&self, path: &Path) -> std::io::Result<()> {
        match std::fs::symlink_metadata(path)? {
            meta if meta.is_dir() => std::fs::remove_dir_all(path),
            _ => std::fs::remove_file(path),
        }
    }

    fn read(&self, path: &Path, most: u64) -> Read {
        let file = match open_to_read(path) {
            Ok(file) => file,
            Err(not_read) => return not_read,
        };
        if let Some(not_read) = not_a_file_of_at_most(&file, most) {
            return not_read;
        }
        read_at_most(file, most)
    }

    fn list(&self, dir: &Path) -> std::io::Result<Vec<Entry>> {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else { continue };
            entries.push(Entry { name, is_dir: entry.file_type()?.is_dir() });
        }
        Ok(entries)
    }
}

/// `path` opened to read: never followed, never waited on (a FIFO), never
/// anyone's terminal.
fn open_to_read(path: &Path) -> Result<std::fs::File, Read> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY;
    std::fs::OpenOptions::new().read(true).custom_flags(flags).open(path).map_err(|e| match e {
        e if e.kind() == std::io::ErrorKind::NotFound => Read::Missing,
        e if e.raw_os_error() == Some(libc::ELOOP) => Read::NoFile("it is a symbolic link".into()),
        e => Read::Unreadable(format!("it can't be opened: {e}")),
    })
}

/// Why `file` isn't a regular file of at most `most` bytes, if it isn't.
fn not_a_file_of_at_most(file: &std::fs::File, most: u64) -> Option<Read> {
    match file.metadata() {
        Ok(meta) if !meta.is_file() => Some(Read::NoFile("it isn't a regular file".into())),
        Ok(meta) if meta.len() > most => Some(Read::NoFile(format!("it is {} bytes, more than {most}", meta.len()))),
        Ok(_) => None,
        Err(e) => Some(Read::Unreadable(format!("it can't be looked at: {e}"))),
    }
}

/// What `file` holds, if that is at most `most` bytes: one byte past the
/// most is read, in case it grew since it was looked at.
fn read_at_most(file: std::fs::File, most: u64) -> Read {
    let mut bytes = Vec::new();
    match file.take(most + 1).read_to_end(&mut bytes) {
        Ok(_) if bytes.len() as u64 > most => Read::NoFile(format!("it is more than {most} bytes")),
        Ok(_) => Read::Bytes(bytes),
        Err(e) => Read::Unreadable(format!("it can't be read: {e}")),
    }
}
