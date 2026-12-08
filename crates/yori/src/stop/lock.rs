//! Reading the home's lock without ever taking it or making it: whether a
//! daemon holds it, the pid it wrote, and waiting for it to be free.
//!
//! Whether it is held is asked with a shared lock, which is refused while a
//! daemon holds it exclusively and let go of at once (closing the file
//! lets go), as the client crate asks. A daemon starting at that very
//! moment meets it as it would meet the client crate's.

use super::decision::LockSeen;
use std::fs::File;
use std::io::Read as _;
use std::os::fd::AsRawFd as _;
use std::path::Path;
use tokio::time::Instant;

/// The most of the lock file read for its pid.
const MOST_READ: u64 = 64;

/// What `lock` says now. Opened read-only: a missing file is free, and
/// never made.
pub(super) fn seen(lock: &Path) -> std::io::Result<LockSeen> {
    let file = match File::open(lock) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(LockSeen::Free),
        Err(e) => return Err(e),
    };
    if shared(&file, libc::LOCK_NB)? {
        return Ok(LockSeen::Free);
    }
    let mut text = String::new();
    file.take(MOST_READ).read_to_string(&mut text)?;
    Ok(LockSeen::Held(text.lines().next().and_then(|line| line.trim().parse().ok())))
}

/// Wait for `lock` to be free, at most until `deadline`: whether it was.
/// A blocking shared lock on a thread of its own, which the kernel wakes
/// when the lock is free; past the deadline the thread stays blocked until
/// the process exits.
pub(super) async fn freed_by(lock: &Path, deadline: Instant) -> std::io::Result<bool> {
    let file = match File::open(lock) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(e),
    };
    let (took, taken) = tokio::sync::oneshot::channel();
    std::thread::Builder::new().name("yori stop lock".into()).spawn(move || {
        let _ = took.send(shared(&file, 0));
    })?;
    match tokio::time::timeout_at(deadline, taken).await {
        Ok(freed) => freed.map_err(std::io::Error::other)?,
        Err(_) => Ok(false),
    }
}

/// Take a shared lock on `file` (`how`: `LOCK_NB` not to wait), let go of
/// as the file closes: whether it was taken.
fn shared(file: &File, how: libc::c_int) -> std::io::Result<bool> {
    loop {
        // SAFETY: flock on a descriptor we own; no memory is touched.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | how) } == 0 {
            return Ok(true);
        }
        let e = std::io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::EINTR) => continue,
            Some(libc::EWOULDBLOCK) => return Ok(false),
            _ => return Err(e),
        }
    }
}
