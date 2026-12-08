//! Making what was written to a file or a folder reach the disk ("How the relay
//! writes"): `fsync` on Linux; on macOS a plain `fsync` only hands the data to
//! the drive, which may hold it in its cache past a power loss, so
//! `F_FULLFSYNC` is asked instead.

use std::fs::File;

/// Make everything written to `file` (a file or a folder opened to read)
/// reach the disk before this returns.
pub fn to_disk(file: &File) -> std::io::Result<()> {
    imp::to_disk(file)
}

#[cfg(target_os = "macos")]
mod imp {
    use std::fs::File;
    use std::os::unix::io::AsRawFd as _;

    pub fn to_disk(file: &File) -> std::io::Result<()> {
        // SAFETY: fcntl with F_FULLFSYNC takes the descriptor alone and has
        // no memory effects.
        match unsafe { libc::fcntl(file.as_raw_fd(), libc::F_FULLFSYNC) } {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use std::fs::File;

    pub fn to_disk(file: &File) -> std::io::Result<()> {
        file.sync_all()
    }
}
