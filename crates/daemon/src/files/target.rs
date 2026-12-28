//! What a create, a rename, a delete or a write acts on: an entry's name in
//! its folder **as opened**. Everything is done through that one handle, so
//! a folder on the way renamed or swapped for a symlink meanwhile leads the
//! act nowhere else. Symlinks on the way are followed as it is opened; the
//! entry itself never is.

use super::{AlreadyExists, io_error, real, resolve};
use anyhow::{Context as _, Result, bail};
use rustix::fs::{self, AtFlags, CWD, Mode, OFlags, RenameFlags};
use rustix::io::Errno;
use std::ffi::OsString;
use std::os::fd::OwnedFd;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use yori_proto::MAX_PATH;

/// How a folder is opened to act in it: with `O_PATH`, which needs only
/// leave to enter the folder, as acting by path would.
#[cfg(target_os = "linux")]
const TO_ACT_IN: OFlags = OFlags::PATH;
#[cfg(not(target_os = "linux"))]
const TO_ACT_IN: OFlags = OFlags::RDONLY;

/// An entry, there or not yet, in its folder as opened.
#[derive(Debug, Clone)]
pub(super) struct Target {
    pub(super) folder: Arc<OwnedFd>,
    pub(super) name: OsString,
    /// Where it is, for saying so: the folder's path, every symlink
    /// followed, and the name.
    pub(super) path: PathBuf,
}

/// Which file or folder this is, whatever it is called: its device and
/// inode. Two spellings of one name are the same entry on a file system
/// that ignores case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FileId {
    device: u64,
    inode: u64,
}

impl From<&fs::Stat> for FileId {
    #[allow(clippy::unnecessary_cast)] // `dev_t` is `i32` on macOS, `u64` on Linux.
    fn from(st: &fs::Stat) -> FileId {
        FileId { device: st.st_dev as u64, inode: st.st_ino }
    }
}

pub(super) fn is_folder(st: &fs::Stat) -> bool {
    fs::FileType::from_raw_mode(st.st_mode) == fs::FileType::Directory
}

impl Target {
    /// What `path` (resolved against `home`) names, its folder opened.
    /// Refused if it names no entry: `/`, or a last part `.` or `..`.
    pub(super) fn named(path: &str, home: &Path) -> Result<Target> {
        let resolved = named_entry(path, home)?;
        Target::at(&resolved)
    }

    /// The entry at `path`, absolute, its folder opened.
    pub(super) fn at(path: &Path) -> Result<Target> {
        let Some(Component::Normal(name)) = path.components().next_back() else {
            bail!("{} doesn't name a file or folder", path.display())
        };
        let parent = real(path.parent().context("a named entry is in a folder")?)?;
        let folder = Arc::new(open_folder(&parent)?);
        Ok(Target { folder, name: name.to_owned(), path: parent.join(name) })
    }

    /// Its path as the answers say it, exactly: refused if it isn't UTF-8 or
    /// is longer than [`MAX_PATH`]. Asked before anything is changed, so
    /// nothing is done that can't then be told.
    pub(super) fn told(&self) -> Result<String> {
        told_path(&self.path)
    }

    /// What is there now, a symlink as itself.
    pub(super) fn stat(&self) -> Result<fs::Stat> {
        fs::statat(&*self.folder, &self.name, AtFlags::SYMLINK_NOFOLLOW).map_err(|e| io_error(e.into(), &self.path))
    }

    /// Refuse if anything is there, a symlink that leads nowhere included.
    pub(super) fn refuse_existing(&self) -> Result<()> {
        match fs::statat(&*self.folder, &self.name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => Err(AlreadyExists { path: self.path.clone() }.into()),
            Err(Errno::NOENT) => Ok(()),
            Err(e) => Err(io_error(e.into(), &self.path)),
        }
    }

    /// Flush its folder, so what was done in it survives a crash.
    pub(super) fn flush_folder(&self) {
        flush_folder(&self.folder);
    }

    /// Rename it to `to`, never over what is there ([`AlreadyExists`]). A
    /// file system that can't do both at once is checked first instead.
    pub(super) fn rename_to_free(&self, to: &Target) -> Result<()> {
        match fs::renameat_with(&*self.folder, &self.name, &*to.folder, &to.name, RenameFlags::NOREPLACE) {
            Ok(()) => return Ok(()),
            Err(e) if !lacks_no_replace(e) => return Err(self.rename_error(e, to)),
            Err(_) => {}
        }
        to.refuse_existing()?;
        fs::renameat(&*self.folder, &self.name, &*to.folder, &to.name).map_err(|e| self.rename_error(e, to))
    }

    fn rename_error(&self, e: Errno, to: &Target) -> anyhow::Error {
        match e {
            Errno::EXIST | Errno::NOTEMPTY => AlreadyExists { path: to.path.clone() }.into(),
            // `to`'s folder is open, so what isn't there is this.
            Errno::NOENT => io_error(e.into(), &self.path),
            e => io_error(e.into(), &to.path),
        }
    }
}

/// `path` resolved against `home`, once its last part is seen to be a name.
/// Read from the text, since [`Path`] drops a last `.` as if it weren't
/// there.
pub(super) fn named_entry(path: &str, home: &Path) -> Result<PathBuf> {
    let resolved = resolve(path, home)?;
    if matches!(path.trim_end_matches('/').rsplit('/').next(), Some("" | "." | "..")) {
        bail!("{path} doesn't name a file or folder");
    }
    Ok(resolved)
}

pub(super) fn told_path(path: &Path) -> Result<String> {
    let Some(text) = path.to_str() else { bail!("{} isn't valid UTF-8", path.display()) };
    if text.len() > MAX_PATH {
        bail!("{} is longer than {MAX_PATH} bytes", path.display());
    }
    Ok(text.to_string())
}

/// Open the folder at `path`, symlinks followed, to act in it.
pub(super) fn open_folder(path: &Path) -> Result<OwnedFd> {
    let flags = TO_ACT_IN | OFlags::DIRECTORY | OFlags::CLOEXEC;
    fs::openat(CWD, path, flags, Mode::empty()).map_err(|e| io_error(e.into(), path))
}

/// Flush `folder`: opened again to read, which flushing needs. One that
/// can't be read is left to the system to flush.
pub(super) fn flush_folder(folder: &OwnedFd) {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    if let Ok(readable) = fs::openat(folder, ".", flags, Mode::empty()) {
        let _ = fs::fsync(&readable);
    }
}

/// Whether `e` says the file system (or the system) has no rename that
/// refuses to replace.
fn lacks_no_replace(e: Errno) -> bool {
    e == Errno::NOSYS || e == Errno::INVAL || e == Errno::NOTSUP || e == Errno::OPNOTSUPP
}
