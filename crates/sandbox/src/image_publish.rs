//! Safe atomic publication, cache locking, and crash recovery for signed sandbox base images.

use crate::config::SandboxPaths;
use crate::download::download_signed_image_locked;
use crate::image::{
    BaseImageLayout, IMAGE_MANIFEST_FILE, IMAGE_MANIFEST_SIG_FILE, ImageStatus, VerifiedImageSnapshot,
    allow_unsigned_dev_images, base_image_is_current, inspect_base_image,
};
use crate::provider::{SandboxError, SandboxProgress};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) const STAGING_PREFIX: &str = ".staging-image-";
const STAGING_OWNER_MARKER: &str = ".yori-image-staging";
const IMAGE_LOCK_POLL: Duration = Duration::from_millis(50);
const IMAGE_LOCK_TIMEOUT: Duration = Duration::from_secs(300);

/// Exclusive advisory lock scoped to an image cache directory (`<parent>/.yori-image.lock`)
/// so separate daemons sharing `YORI_SANDBOX_IMAGE_DIR` serialize downloads and recovery.
#[derive(Debug)]
pub(crate) struct ImageCacheLock {
    _file: File,
}

/// Verified base image paired with the optional legacy cache lock that supplied it,
/// keeping the legacy cache serialized until `prepare_launch_files` finishes pinning.
pub(crate) struct LockedBaseImage {
    pub layout: BaseImageLayout,
    _legacy_lock: Option<ImageCacheLock>,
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
    lock_file_cancellable(&file, &lock_path, cancelled, timeout)?;
    #[cfg(not(unix))]
    let _ = (cancelled, timeout);
    Ok(ImageCacheLock { _file: file })
}

#[cfg(unix)]
fn lock_file_cancellable(
    file: &File,
    lock_path: &Path,
    cancelled: &AtomicBool,
    timeout: Duration,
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
            return Err(SandboxError::HelperFailed(
                "timed out waiting for another sandbox image download to finish".into(),
            ));
        }
        std::thread::sleep(IMAGE_LOCK_POLL);
    }
}

pub(crate) struct ImageResolveCtx<'a> {
    pub paths: &'a SandboxPaths,
    pub cache: &'a Mutex<Option<VerifiedImageSnapshot>>,
    pub cancelled: &'a AtomicBool,
}

pub(crate) fn resolve_base_image_cached(
    ctx: ImageResolveCtx<'_>,
    preverified: Option<&BaseImageLayout>,
    on_progress: &mut dyn FnMut(SandboxProgress),
    img_lock: &ImageCacheLock,
) -> Result<LockedBaseImage, SandboxError> {
    let image_dir = ctx.paths.image_dir();
    recover_interrupted_image_publish(&image_dir, img_lock);
    if let Some(pre) = preverified {
        let legacy_lock = lock_legacy_if_backing(&image_dir, pre, ctx.cancelled)?;
        if ctx.cache.lock().unwrap().as_ref().is_some_and(|snap| snap.matches_disk(pre)) {
            return Ok(LockedBaseImage { layout: pre.clone(), _legacy_lock: legacy_lock });
        }
    }
    let locked = resolve_base_image_locked(ctx.paths, ctx.cancelled, on_progress, img_lock)?;
    *ctx.cache.lock().unwrap() = VerifiedImageSnapshot::capture(locked.layout.clone());
    Ok(locked)
}

pub(crate) fn resolve_base_image_locked(
    paths: &SandboxPaths,
    cancelled: &AtomicBool,
    on_progress: &mut dyn FnMut(SandboxProgress),
    img_lock: &ImageCacheLock,
) -> Result<LockedBaseImage, SandboxError> {
    let image_dir = paths.image_dir();
    recover_interrupted_image_publish(&image_dir, img_lock);
    match inspect_base_image(&image_dir) {
        ImageStatus::Ready(layout) if image_layout_usable(&layout) => {
            return Ok(LockedBaseImage { layout, _legacy_lock: None });
        }
        ImageStatus::Corrupt(why) => return Err(SandboxError::ImageCorrupt(why)),
        ImageStatus::Ready(_) | ImageStatus::Missing(_) => {}
    }
    if let Some(locked) = try_resolve_legacy_base_image(&image_dir, paths, cancelled)? {
        return Ok(locked);
    }
    let layout = download_signed_image_locked(&image_dir, cancelled, on_progress, img_lock)?;
    Ok(LockedBaseImage { layout, _legacy_lock: None })
}

fn try_resolve_legacy_base_image(
    primary_dir: &Path,
    paths: &SandboxPaths,
    cancelled: &AtomicBool,
) -> Result<Option<LockedBaseImage>, SandboxError> {
    let Some(legacy) = paths.legacy_image_dir() else { return Ok(None) };
    let legacy_lock = lock_legacy_dir(primary_dir, &legacy, cancelled)?;
    match inspect_base_image(&legacy) {
        ImageStatus::Ready(layout) if image_layout_usable(&layout) => {
            Ok(Some(LockedBaseImage { layout, _legacy_lock: legacy_lock }))
        }
        _ => Ok(None),
    }
}

fn image_layout_usable(layout: &BaseImageLayout) -> bool {
    base_image_is_current(&layout.version) || allow_unsigned_dev_images()
}

fn lock_legacy_dir(
    primary: &Path,
    legacy: &Path,
    cancelled: &AtomicBool,
) -> Result<Option<ImageCacheLock>, SandboxError> {
    if same_parent_dir(primary, legacy) {
        return Ok(None);
    }
    let lock = acquire_image_cache_lock(legacy, cancelled)?;
    recover_interrupted_image_publish(legacy, &lock);
    Ok(Some(lock))
}

fn lock_legacy_if_backing(
    primary: &Path,
    pre: &BaseImageLayout,
    cancelled: &AtomicBool,
) -> Result<Option<ImageCacheLock>, SandboxError> {
    let Some(pre_dir) = pre.kernel.parent() else { return Ok(None) };
    lock_legacy_dir(primary, pre_dir, cancelled)
}

fn same_parent_dir(a: &Path, b: &Path) -> bool {
    let (pa, pb) = (a.parent().unwrap_or(a), b.parent().unwrap_or(b));
    pa == pb || matches!((fs::canonicalize(pa), fs::canonicalize(pb)), (Ok(ca), Ok(cb)) if ca == cb)
}

/// Create a new exclusive staging directory under `image_dir`'s parent marked as
/// owned by `image_dir` so crash recovery never deletes unrelated directories.
pub(crate) fn create_unique_staging_dir(image_dir: &Path, _lock: &ImageCacheLock) -> Result<PathBuf, SandboxError> {
    let parent = image_dir.parent().unwrap_or(image_dir);
    let owner = expected_staging_owner(image_dir);
    let pid = std::process::id();
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    for attempt in 0u32..1024 {
        let candidate = parent.join(format!("{STAGING_PREFIX}{pid}-{nanos}-{attempt}"));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&candidate) {
            Ok(()) => {
                fs::write(candidate.join(STAGING_OWNER_MARKER), owner.as_bytes()).map_err(|e| {
                    let _ = fs::remove_dir_all(&candidate);
                    SandboxError::Io(format!("write staging marker {}: {e}", candidate.display()))
                })?;
                return Ok(candidate);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(SandboxError::Io(format!("create staging dir {}: {e}", candidate.display()))),
        }
    }
    Err(SandboxError::Io("exhausted unique staging directory names".into()))
}

fn expected_staging_owner(image_dir: &Path) -> String {
    let name = image_dir.file_name().and_then(|n| n.to_str()).unwrap_or("image");
    format!("yori-image-target:{name}\n")
}

/// Verify `dir` (if present) is a regular directory containing only known Yori
/// base-image regular files so we never overwrite or delete custom user data.
pub(crate) fn ensure_safe_image_target(image_dir: &Path) -> Result<(), SandboxError> {
    ensure_known_image_files(image_dir, false)
}

fn ensure_known_image_files(dir: &Path, allow_staging_marker: bool) -> Result<(), SandboxError> {
    if !dir.exists() {
        return Ok(());
    }
    if !dir.is_dir() {
        return Err(SandboxError::Config(format!("image target {} is not a directory", dir.display())));
    }
    for entry in fs::read_dir(dir).map_err(|e| SandboxError::Io(format!("read {}: {e}", dir.display())))? {
        let entry = entry.map_err(|e| SandboxError::Io(format!("read {}: {e}", dir.display())))?;
        let name = entry.file_name();
        let ft = entry.file_type().map_err(|e| SandboxError::Io(format!("stat {}: {e}", entry.path().display())))?;
        if !is_allowed_image_entry(&name, allow_staging_marker) || !ft.is_file() {
            return Err(SandboxError::Config(format!(
                "refusing to overwrite custom image directory {} containing unexpected entry '{}'",
                dir.display(),
                name.to_string_lossy()
            )));
        }
    }
    Ok(())
}

fn is_allowed_image_entry(name: &std::ffi::OsStr, allow_staging_marker: bool) -> bool {
    const KNOWN: [&str; 5] = [IMAGE_MANIFEST_FILE, IMAGE_MANIFEST_SIG_FILE, "vmlinux", "initrd.img", "rootfs.img"];
    KNOWN.iter().any(|k| name == *k) || (allow_staging_marker && name == STAGING_OWNER_MARKER)
}

/// Restore a verified base image directory if a previous repair crashed between
/// moving the old image to `<name>.yori-prev` and renaming staging into place,
/// and reclaim verified abandoned `.staging-image-*` directories owned by this
/// image target while holding the image-cache lock.
pub(crate) fn recover_interrupted_image_publish(image_dir: &Path, _lock: &ImageCacheLock) {
    restore_interrupted_backup(image_dir);
    remove_leftover_staging_marker(image_dir);
    cleanup_abandoned_staging_dirs(image_dir, None);
}

fn remove_leftover_staging_marker(image_dir: &Path) {
    let marker = image_dir.join(STAGING_OWNER_MARKER);
    let Ok(meta) = fs::symlink_metadata(&marker) else { return };
    if meta.is_file() && fs::read_to_string(&marker).is_ok_and(|s| s == expected_staging_owner(image_dir)) {
        let _ = fs::remove_file(&marker);
        let _ = crate::config::sync_dir(image_dir);
    }
}

fn restore_interrupted_backup(image_dir: &Path) {
    let backup = image_backup_path(image_dir);
    if !image_dir.exists() && backup.is_dir() && ensure_safe_image_target(&backup).is_ok() {
        let _ = fs::rename(&backup, image_dir);
        if let Some(parent) = image_dir.parent() {
            let _ = crate::config::sync_dir(parent);
        }
    }
}

fn cleanup_abandoned_staging_dirs(image_dir: &Path, keep: Option<&Path>) {
    let Some(parent) = image_dir.parent() else { return };
    let Ok(entries) = fs::read_dir(parent) else { return };
    let owner = expected_staging_owner(image_dir);
    let canon_target = fs::canonicalize(image_dir).ok();
    for entry in entries.flatten() {
        let path = entry.path();
        if path == image_dir
            || keep == Some(path.as_path())
            || canon_target.as_ref().is_some_and(|t| fs::canonicalize(&path).ok().as_ref() == Some(t))
            || !is_staging_dir_name(&entry.file_name())
        {
            continue;
        }
        if is_owned_abandoned_staging_dir(&entry, &path, &owner) {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

fn is_owned_abandoned_staging_dir(entry: &fs::DirEntry, path: &Path, expected_owner: &str) -> bool {
    if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
        return false;
    }
    let marker = path.join(STAGING_OWNER_MARKER);
    let Ok(meta) = fs::symlink_metadata(&marker) else { return false };
    meta.is_file()
        && fs::read_to_string(&marker).is_ok_and(|s| s == expected_owner)
        && ensure_known_image_files(path, true).is_ok()
}

fn is_staging_dir_name(name: &std::ffi::OsStr) -> bool {
    name.to_str().and_then(|s| s.strip_prefix(STAGING_PREFIX)).is_some_and(|rest| {
        !rest.is_empty() && rest.split('-').all(|seg| !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_digit()))
    })
}

fn image_backup_path(image_dir: &Path) -> PathBuf {
    let name = image_dir.file_name().and_then(|n| n.to_str()).unwrap_or("image");
    image_dir.with_file_name(format!("{name}.yori-prev"))
}

pub(crate) fn publish_staging_dir(
    staging: &Path,
    image_dir: &Path,
    _lock: &ImageCacheLock,
) -> Result<BaseImageLayout, SandboxError> {
    restore_interrupted_backup(image_dir);
    let backup = image_backup_path(image_dir);
    let had_existing = move_existing_image_to_backup(image_dir, &backup)?;
    if let Err(e) = fs::rename(staging, image_dir) {
        rollback_image_publish(had_existing, &backup, image_dir);
        return Err(SandboxError::Io(format!("publish sandbox image: {e}")));
    }
    sync_parent_dir(image_dir)?;
    remove_leftover_staging_marker(image_dir);
    match inspect_base_image(image_dir) {
        ImageStatus::Ready(layout) => {
            if had_existing && ensure_safe_image_target(&backup).is_ok() {
                let _ = fs::remove_dir_all(&backup);
                let _ = sync_parent_dir(image_dir);
            }
            Ok(layout)
        }
        ImageStatus::Missing(msg) | ImageStatus::Corrupt(msg) => {
            rollback_image_publish(had_existing, &backup, image_dir);
            Err(SandboxError::ImageCorrupt(msg))
        }
    }
}

fn rollback_image_publish(had_existing: bool, backup: &Path, image_dir: &Path) {
    if had_existing && backup.is_dir() && ensure_safe_image_target(backup).is_ok() {
        let _ = fs::remove_dir_all(image_dir);
        let _ = fs::rename(backup, image_dir);
        let _ = sync_parent_dir(image_dir);
    }
}

fn move_existing_image_to_backup(image_dir: &Path, backup: &Path) -> Result<bool, SandboxError> {
    if backup.exists() {
        ensure_safe_image_target(backup)?;
        fs::remove_dir_all(backup).map_err(|e| SandboxError::Io(format!("clear stale image backup: {e}")))?;
    }
    if !image_dir.exists() {
        return Ok(false);
    }
    ensure_safe_image_target(image_dir)?;
    fs::rename(image_dir, backup).map_err(|e| SandboxError::Io(format!("backup existing image dir: {e}")))?;
    sync_parent_dir(image_dir)?;
    Ok(true)
}

fn sync_parent_dir(path: &Path) -> Result<(), SandboxError> {
    if let Some(parent) = path.parent() {
        crate::config::sync_dir(parent)?;
    }
    Ok(())
}
