//! Cross-process advisory locking for sandbox base image caches.

use crate::provider::SandboxError;
use std::fs::{self, File, OpenOptions};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const IMAGE_LOCK_POLL: Duration = Duration::from_millis(50);
const IMAGE_LOCK_TIMEOUT: Duration = Duration::from_secs(300);

/// Exclusive advisory lock scoped to an image cache directory (`<parent>/.yori-image.lock`)
/// so separate daemons sharing `YORI_SANDBOX_IMAGE_DIR` serialize downloads and recovery.
#[derive(Debug)]
pub(crate) struct ImageCacheLock {
    _file: File,
}

pub(crate) fn acquire_image_cache_lock(
    image_dir: &Path,
    cancelled: &AtomicBool,
) -> Result<ImageCacheLock, SandboxError> {
    acquire_image_cache_lock_with_timeout(image_dir, cancelled, IMAGE_LOCK_TIMEOUT)
}

pub(crate) fn acquire_image_cache_lock_with_timeout(
    image_dir: &Path,
    cancelled: &AtomicBool,
    timeout: Duration,
) -> Result<ImageCacheLock, SandboxError> {
    let parent = image_dir.parent().unwrap_or(image_dir);
    fs::create_dir_all(parent).map_err(|e| SandboxError::Io(format!("create directory {}: {e}", parent.display())))?;
    let lock_path = parent.join(".yori-image.lock");
    let mut opts = OpenOptions::new();
    opts.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(&lock_path).map_err(|e| SandboxError::Io(format!("open {}: {e}", lock_path.display())))?;
    #[cfg(unix)]
    lock_file_cancellable(
        &file,
        &lock_path,
        cancelled,
        timeout,
        "timed out waiting for another sandbox image download to finish",
    )?;
    #[cfg(not(unix))]
    let _ = (cancelled, timeout);
    Ok(ImageCacheLock { _file: file })
}

#[cfg(unix)]
pub(crate) fn lock_file_cancellable(
    file: &File,
    lock_path: &Path,
    cancelled: &AtomicBool,
    timeout: Duration,
    timeout_msg: &str,
) -> Result<(), SandboxError> {
    use std::os::unix::io::AsRawFd;
    let started = Instant::now();
    loop {
        if cancelled.load(Ordering::SeqCst) {
            return Err(SandboxError::HelperFailed("sandbox operation cancelled because daemon is stopping".into()));
        }
        // SAFETY: `file` is a valid open descriptor and `LOCK_EX | LOCK_NB` is a standard flock flag.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::WouldBlock && err.raw_os_error() != Some(libc::EINTR) {
            return Err(SandboxError::Io(format!("lock {}: {err}", lock_path.display())));
        }
        if started.elapsed() >= timeout {
            return Err(SandboxError::HelperFailed(timeout_msg.into()));
        }
        std::thread::sleep(IMAGE_LOCK_POLL);
    }
}
