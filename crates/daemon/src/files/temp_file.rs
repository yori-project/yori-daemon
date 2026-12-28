//! The temporary file an upload's bytes go to, in the folder it is for.

use super::target::Target;
use super::{io_error, random_hex};
use anyhow::{Result, bail};
use rustix::fs::{self, AtFlags, Mode, OFlags};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fs::File;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A temporary file being written, removed when dropped unless it was
/// [`TempFile::keep`]ed (renamed into place). It is made in, and removed
/// from, its folder as opened, whatever the folder's path leads to now.
pub struct TempFile {
    folder: Arc<OwnedFd>,
    name: String,
    path: PathBuf,
    kept: bool,
}

impl TempFile {
    /// A new temporary file for `name` in `folder` (at `path`), 0600: its
    /// guard and the file, open for writing.
    pub(super) fn in_folder(folder: &Arc<OwnedFd>, path: &Path, name: &str) -> Result<(TempFile, File)> {
        // Kept short enough for any name: at most the name's first 64
        // bytes (cut where a character starts), then the random part.
        let mut cut = name.len().min(64);
        while !name.is_char_boundary(cut) {
            cut -= 1;
        }
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let private = Mode::RUSR | Mode::WUSR;
        for _ in 0..8 {
            let temp_name = format!(".{}.yori-{}", &name[..cut], random_hex());
            match fs::openat(&**folder, temp_name.as_str(), flags, private) {
                Ok(fd) => {
                    let path = path.join(&temp_name);
                    let temp = TempFile { folder: folder.clone(), name: temp_name, path, kept: false };
                    // Whatever the umask left.
                    fs::fchmod(&fd, private).map_err(|e| io_error(e.into(), &temp.path))?;
                    return Ok((temp, File::from(fd)));
                }
                Err(Errno::EXIST) => continue,
                Err(e) => return Err(io_error(e.into(), path)),
            }
        }
        bail!("no temporary file could be made in {}", path.display())
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    /// Give it the name `name` in `folder` too, never over what is there.
    pub(super) fn link_to(&self, folder: &OwnedFd, name: &OsStr) -> rustix::io::Result<()> {
        fs::linkat(&*self.folder, self.name.as_str(), folder, name, AtFlags::empty())
    }

    /// It, as an entry to rename.
    pub(super) fn entry(&self) -> Target {
        Target { folder: self.folder.clone(), name: self.name.clone().into(), path: self.path.clone() }
    }

    pub(super) fn keep(mut self) {
        self.kept = true;
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if !self.kept {
            let _ = fs::unlinkat(&*self.folder, self.name.as_str(), AtFlags::empty());
        }
    }
}
