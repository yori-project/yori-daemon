use anyhow::{Context as _, Result, ensure};
use std::ffi::CString;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct CheckedFolder {
    directory: Arc<File>,
    identity: (u64, u64),
}

impl CheckedFolder {
    pub(crate) fn capture(path: &Path) -> Result<Self> {
        ensure!(path.is_absolute(), "a checked launch needs an absolute folder");
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(open_flags())
            .open(path)
            .context("the checked folder is unavailable")?;
        let metadata = directory.metadata().context("the checked folder is unavailable")?;
        ensure!(metadata.is_dir() && metadata.nlink() > 0, "the checked folder is unavailable");
        Ok(Self { directory: Arc::new(directory), identity: (metadata.dev(), metadata.ino()) })
    }

    pub(crate) fn open(path: &Path, identity: (u64, u64)) -> Result<Self> {
        let folder = Self::capture(path)?;
        ensure!(folder.identity == identity, "the checked folder changed before launch");
        Ok(folder)
    }

    pub(crate) fn identity(&self) -> (u64, u64) {
        self.identity
    }

    pub(crate) fn pin(&self) -> Arc<File> {
        self.directory.clone()
    }

    pub(crate) fn configure(&self, command: &mut std::process::Command, path: &Path) -> Result<()> {
        let path = CString::new(path.as_os_str().as_bytes()).context("invalid checked folder")?;
        let folder = self.clone();
        unsafe {
            command.pre_exec(move || folder.enter(&path));
        }
        Ok(())
    }

    fn enter(&self, path: &CString) -> io::Result<()> {
        let descriptor = self.directory.as_raw_fd();
        let mut status = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe { libc::fstat(descriptor, status.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        self.validate(unsafe { status.assume_init_ref() })?;
        if unsafe { libc::fchdir(descriptor) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if unsafe { libc::stat(path.as_ptr(), status.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        self.validate(unsafe { status.assume_init_ref() })
    }

    #[allow(clippy::unnecessary_cast)]
    fn validate(&self, status: &libc::stat) -> io::Result<()> {
        if (status.st_dev as u64, status.st_ino as u64) != self.identity
            || status.st_mode & libc::S_IFMT != libc::S_IFDIR
            || status.st_nlink == 0
        {
            return Err(io::Error::from_raw_os_error(libc::ESTALE));
        }
        Ok(())
    }
}

impl PartialEq for CheckedFolder {
    fn eq(&self, other: &Self) -> bool {
        self.identity == other.identity
    }
}

impl Eq for CheckedFolder {}

fn open_flags() -> i32 {
    #[cfg(target_os = "linux")]
    let access = libc::O_PATH;
    #[cfg(target_os = "macos")]
    let access = libc::O_SEARCH;
    access | libc::O_DIRECTORY | libc::O_CLOEXEC
}

#[cfg(test)]
mod tests;
