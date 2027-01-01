//! Safe atomic publication, cache locking, and crash recovery for signed sandbox base images.

use crate::config::SandboxPaths;
use crate::download::download_signed_image_locked;
use crate::image::{
    BaseImageLayout, IMAGE_MANIFEST_FILE, IMAGE_MANIFEST_SIG_FILE, ImageStatus, allow_unsigned_dev_images,
    base_image_is_current, inspect_base_image,
};
use crate::provider::{SandboxError, SandboxProgress};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) const STAGING_PREFIX: &str = ".staging-image-";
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

/// Create a new exclusive staging directory under `parent` without ever
/// deleting or reusing an existing directory owned by something else.
pub(crate) fn create_unique_staging_dir(parent: &Path, _lock: &ImageCacheLock) -> Result<PathBuf, SandboxError> {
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
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(SandboxError::Io(format!("create staging dir {}: {e}", candidate.display()))),
        }
    }
    Err(SandboxError::Io("exhausted unique staging directory names".into()))
}

/// Verify `dir` (if present) is a regular directory containing only known Yori
/// base-image regular files so we never overwrite or delete custom user data.
pub(crate) fn ensure_safe_image_target(image_dir: &Path) -> Result<(), SandboxError> {
    if !image_dir.exists() {
        return Ok(());
    }
    if !image_dir.is_dir() {
        return Err(SandboxError::Config(format!("image target {} is not a directory", image_dir.display())));
    }
    let known = [IMAGE_MANIFEST_FILE, IMAGE_MANIFEST_SIG_FILE, "vmlinux", "initrd.img", "rootfs.img"];
    for entry in fs::read_dir(image_dir).map_err(|e| SandboxError::Io(format!("read {}: {e}", image_dir.display())))? {
        let entry = entry.map_err(|e| SandboxError::Io(format!("read {}: {e}", image_dir.display())))?;
        let name = entry.file_name();
        let ft = entry.file_type().map_err(|e| SandboxError::Io(format!("stat {}: {e}", entry.path().display())))?;
        if !known.iter().any(|k| name == *k) || !ft.is_file() {
            return Err(SandboxError::Config(format!(
                "refusing to overwrite custom image directory {} containing unexpected entry '{}'",
                image_dir.display(),
                name.to_string_lossy()
            )));
        }
    }
    Ok(())
}

/// Restore a verified base image directory if a previous repair crashed between
/// moving the old image to `<name>.yori-prev` and renaming staging into place,
/// and reclaim verified abandoned `.staging-image-*` directories while holding
/// the image-cache lock.
pub(crate) fn recover_interrupted_image_publish(image_dir: &Path, _lock: &ImageCacheLock) {
    restore_interrupted_backup(image_dir);
    cleanup_abandoned_staging_dirs(image_dir, None);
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
    for entry in entries.flatten() {
        let path = entry.path();
        if keep == Some(path.as_path()) || !is_staging_dir_name(&entry.file_name()) {
            continue;
        }
        if entry.file_type().is_ok_and(|ft| ft.is_dir()) && ensure_safe_image_target(&path).is_ok() {
            let _ = fs::remove_dir_all(&path);
        }
    }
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

/// File metadata stamp used under [`ImageCacheLock`] to confirm a recently
/// SHA-256-verified base image has not been replaced on disk before launch,
/// avoiding a duplicate 1.5 GiB rootfs re-hash on unchanged cold starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VerifiedImageSnapshot {
    pub layout: BaseImageLayout,
    stamps: [FileStamp; 3],
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
    dev: u64,
    ino: u64,
}

impl VerifiedImageSnapshot {
    pub(crate) fn capture(layout: BaseImageLayout) -> Option<Self> {
        let stamps = [file_stamp(&layout.kernel)?, file_stamp(&layout.initrd)?, file_stamp(&layout.rootfs)?];
        Some(Self { layout, stamps })
    }

    pub(crate) fn matches_disk(&self, expected: &BaseImageLayout) -> bool {
        if &self.layout != expected {
            return false;
        }
        let Some(current) = Self::capture(expected.clone()) else { return false };
        if current.stamps != self.stamps {
            return false;
        }
        let Some(dir) = expected.kernel.parent() else { return false };
        matches!(crate::image::inspect_base_image_quick(dir), ImageStatus::Ready(q) if q == *expected)
    }
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    #[cfg(unix)]
    let (dev, ino) = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    };
    #[cfg(not(unix))]
    let (dev, ino) = (0, 0);
    Some(FileStamp { len: meta.len(), modified: meta.modified().ok(), dev, ino })
}
