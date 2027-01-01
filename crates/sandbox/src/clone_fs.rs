//! Pinned Unix descriptor (`openat`/`fstatat`/`O_NOFOLLOW`/`O_NONBLOCK`) helpers
//! used by [`crate::clone_git`] to validate Git metadata without TOCTOU swaps or FIFO stalls.

#[cfg(unix)]
use crate::provider::SandboxError;
#[cfg(unix)]
use std::fs::{self, File};
#[cfg(unix)]
use std::io::Read;
#[cfg(unix)]
use std::path::Path;

#[cfg(unix)]
pub(crate) type DevIno = (u64, u64);

#[cfg(unix)]
pub(crate) fn file_dev_ino(file: &File) -> Result<DevIno, SandboxError> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata().map_err(|e| SandboxError::Io(format!("stat git descriptor: {e}")))?;
    Ok((m.dev(), m.ino()))
}

#[cfg(unix)]
pub(crate) fn path_dev_ino_nofollow(path: &Path) -> Result<DevIno, SandboxError> {
    use std::os::unix::fs::MetadataExt;
    let m = fs::symlink_metadata(path).map_err(|e| SandboxError::Config(format!("stat {}: {e}", path.display())))?;
    if !m.file_type().is_dir() {
        return Err(SandboxError::Config(format!("{} is no longer a directory", path.display())));
    }
    Ok((m.dev(), m.ino()))
}

#[cfg(unix)]
pub(crate) fn ensure_entry_absent(parent: &File, name: &std::ffi::CStr, message: &str) -> Result<(), SandboxError> {
    use std::os::unix::io::AsRawFd;
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `parent` is a valid directory fd and `name` is NUL-terminated.
    let rc = unsafe { libc::fstatat(parent.as_raw_fd(), name.as_ptr(), st.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
    if rc == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOENT) {
        return Err(SandboxError::Config(message.into()));
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn open_dir_nofollow(parent: &File, name: &std::ffi::CStr, label: &str) -> Result<File, SandboxError> {
    use std::os::unix::io::{AsRawFd, FromRawFd};
    // SAFETY: `parent` is a valid directory fd and `name` is NUL-terminated.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(SandboxError::Config(format!(
            "invalid or unsupported {label}: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: `fd` is a newly opened owned file descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(unix)]
pub(crate) fn open_optional_dir_nofollow(
    parent: &File,
    name: &std::ffi::CStr,
    label: &str,
) -> Result<Option<File>, SandboxError> {
    use std::os::unix::io::{AsRawFd, FromRawFd};
    // SAFETY: `parent` is a valid directory fd and `name` is NUL-terminated.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ENOENT) {
            return Ok(None);
        }
        return Err(SandboxError::Config(format!("invalid or unsupported {label}: {err}")));
    }
    // SAFETY: `fd` is a newly opened owned file descriptor.
    Ok(Some(unsafe { File::from_raw_fd(fd) }))
}

#[cfg(unix)]
pub(crate) fn read_regular_nofollow(
    parent: &File,
    name: &std::ffi::CStr,
    limit: usize,
    label: &str,
) -> Result<Vec<u8>, SandboxError> {
    use std::os::unix::io::{AsRawFd, FromRawFd};
    // Open non-blocking so a hostile FIFO at `.git/config` or `.git/HEAD`
    // cannot stall the daemon worker before the `S_IFREG` check below.
    // SAFETY: `parent` is a valid directory fd and `name` is NUL-terminated.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(SandboxError::Config(format!("open {label}: {}", std::io::Error::last_os_error())));
    }
    // SAFETY: `fd` is a newly opened owned file descriptor.
    let file = unsafe { File::from_raw_fd(fd) };
    let meta = file.metadata().map_err(|e| SandboxError::Io(format!("stat {label}: {e}")))?;
    if !meta.is_file() {
        return Err(SandboxError::Config(format!("{label} must be a regular file")));
    }
    let mut out = Vec::new();
    file.take((limit + 1) as u64).read_to_end(&mut out).map_err(|e| SandboxError::Io(format!("read {label}: {e}")))?;
    if out.len() > limit {
        return Err(SandboxError::Config(format!("{label} exceeds maximum supported size")));
    }
    Ok(out)
}

#[cfg(unix)]
pub(crate) fn optional_entry_is_regular(
    parent: &File,
    name: &std::ffi::CStr,
    label: &str,
) -> Result<bool, SandboxError> {
    use std::os::unix::io::AsRawFd;
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `parent` is a valid directory fd and `name` is NUL-terminated.
    if unsafe { libc::fstatat(parent.as_raw_fd(), name.as_ptr(), st.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ENOENT) {
            return Ok(false);
        }
        return Err(SandboxError::Io(format!("stat {label}: {err}")));
    }
    // SAFETY: `fstatat` succeeded.
    if (unsafe { st.assume_init() }.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return Err(SandboxError::Config(format!("unsupported non-regular git metadata entry '{label}'")));
    }
    Ok(true)
}
