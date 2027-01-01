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

/// Write and fsync an ownership marker file before a crash-sensitive rename.
pub(crate) fn write_synced_marker(path: &Path, contents: &[u8]) -> Result<(), SandboxError> {
    use std::io::Write as _;
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .map_err(|e| SandboxError::Io(format!("create image backup marker {}: {e}", path.display())))?;
    f.write_all(contents)
        .and_then(|()| f.sync_all())
        .map_err(|e| SandboxError::Io(format!("sync image backup marker {}: {e}", path.display())))
}

/// Stage and fsync an ownership marker outside the live image dir, then install it atomically.
pub(crate) fn install_synced_marker_atomic(
    dst: &Path,
    tmp_staging: &Path,
    contents: &[u8],
) -> Result<(), SandboxError> {
    if let Err(e) = write_synced_marker(tmp_staging, contents) {
        let _ = fs::remove_file(tmp_staging);
        return Err(e);
    }
    if let Err(e) = fs::rename(tmp_staging, dst) {
        let _ = fs::remove_file(tmp_staging);
        return Err(SandboxError::Io(format!("install image backup marker {}: {e}", dst.display())));
    }
    Ok(())
}

pub(crate) fn image_marker_tmp_path(image_dir: &Path) -> std::path::PathBuf {
    let name = image_dir.file_name().and_then(|n| n.to_str()).unwrap_or("image");
    image_dir.with_file_name(format!(".{name}.yori-backup-marker.tmp"))
}

pub(crate) fn expected_staging_owner(image_dir: &Path) -> String {
    let name = image_dir.file_name().and_then(|n| n.to_str()).unwrap_or("image");
    format!("yori-image-target:{name}\n")
}

pub(crate) fn sync_parent_dir(path: &Path) -> Result<(), SandboxError> {
    if let Some(parent) = path.parent() {
        crate::config::sync_dir(parent)?;
    }
    Ok(())
}

pub(crate) fn image_backup_path(image_dir: &Path) -> std::path::PathBuf {
    let name = image_dir.file_name().and_then(|n| n.to_str()).unwrap_or("image");
    image_dir.with_file_name(format!("{name}.yori-prev"))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_publish::restore_backup_if_absent;

    #[test]
    fn failed_publish_rollback_never_deletes_unowned_destination_dir() {
        let root = std::env::temp_dir().join(format!("yori-sb-rollback-unowned-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let image_dir = root.join("custom-image");
        let backup = image_backup_path(&image_dir);
        fs::create_dir_all(&image_dir).unwrap();
        fs::create_dir_all(&backup).unwrap();
        fs::write(image_dir.join("precious.txt"), b"keep me").unwrap();
        write_synced_marker(&backup.join(".yori-image-backup"), b"test-owner").unwrap();

        restore_backup_if_absent(true, &backup, &image_dir);
        assert_eq!(fs::read(image_dir.join("precious.txt")).unwrap(), b"keep me");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn atomic_backup_marker_install_and_interrupted_temp_recovery() {
        let root = std::env::temp_dir().join(format!("yori-sb-atomic-marker-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let image_dir = root.join("image");
        fs::create_dir_all(&image_dir).unwrap();
        let tmp_marker = image_marker_tmp_path(&image_dir);
        // Simulate a crash mid-marker-write: partial temp file outside image_dir leaves image_dir clean.
        fs::write(&tmp_marker, b"partial").unwrap();
        assert!(crate::image_publish::ensure_safe_image_target(&image_dir).is_ok());
        let lock = acquire_image_cache_lock(&image_dir, &AtomicBool::new(false)).unwrap();
        crate::image_publish::recover_interrupted_image_publish(&image_dir, &lock);
        assert!(!tmp_marker.exists(), "recovery must remove stale marker temp file");

        // Atomic install places the full marker without leaving temp files behind.
        let dst = image_dir.join(".yori-image-backup");
        install_synced_marker_atomic(&dst, &tmp_marker, b"yori-image-target:image\n").unwrap();
        assert!(!tmp_marker.exists());
        assert_eq!(fs::read_to_string(&dst).unwrap(), "yori-image-target:image\n");

        // Oversized staging owner marker must be treated as unowned without deleting the directory.
        let rogue = root.join(".staging-image-999-1-0");
        fs::create_dir_all(&rogue).unwrap();
        fs::write(rogue.join(".yori-image-staging"), vec![b'x'; 256 * 1024]).unwrap();
        crate::image_publish::recover_interrupted_image_publish(&image_dir, &lock);
        assert!(rogue.is_dir(), "staging dir with oversized marker must be treated as unowned");
        let _ = fs::remove_dir_all(&root);
    }
}
