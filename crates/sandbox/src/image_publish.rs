//! Safe atomic publication, cache locking, and crash recovery for signed sandbox base images.

use crate::config::SandboxPaths;
use crate::download::download_signed_image_locked;
use crate::image::{
    BaseImageLayout, IMAGE_MANIFEST_FILE, IMAGE_MANIFEST_SIG_FILE, INITRD_IMAGE_FILE, KERNEL_IMAGE_FILE,
    ROOTFS_IMAGE_FILE, VerifiedImageSnapshot, VerifiedImageStatus, allow_unsigned_dev_images, base_image_is_current,
    base_image_supports_balloon_telemetry, inspect_base_image_verified,
};
#[cfg(test)]
pub(crate) use crate::image_lock::acquire_image_cache_lock_with_timeout;
pub(crate) use crate::image_lock::{ImageCacheLock, acquire_image_cache_lock};
use crate::provider::{SandboxError, SandboxProgress};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const STAGING_PREFIX: &str = ".staging-image-";
const STAGING_OWNER_MARKER: &str = ".yori-image-staging";
const BACKUP_OWNER_MARKER: &str = ".yori-image-backup";

/// Verified base image paired with any legacy cache lock keeping it serialized.
pub(crate) struct LockedBaseImage {
    pub snapshot: VerifiedImageSnapshot,
    _legacy_lock: Option<ImageCacheLock>,
}

#[derive(Clone, Copy)]
pub(crate) struct ImageResolveCtx<'a> {
    pub paths: &'a SandboxPaths,
    pub cache: &'a Mutex<Option<VerifiedImageSnapshot>>,
    pub cancelled: &'a AtomicBool,
    pub prefer_telemetry: bool,
}

pub(crate) fn resolve_base_image_cached(
    ctx: ImageResolveCtx<'_>,
    preverified: Option<&BaseImageLayout>,
    on_progress: &mut dyn FnMut(SandboxProgress),
    img_lock: &ImageCacheLock,
) -> Result<LockedBaseImage, SandboxError> {
    resolve_base_image_cached_with_policy(ctx, preverified, on_progress, img_lock, allow_unsigned_dev_images())
}

pub(crate) fn resolve_base_image_cached_with_policy(
    ctx: ImageResolveCtx<'_>,
    preverified: Option<&BaseImageLayout>,
    on_progress: &mut dyn FnMut(SandboxProgress),
    img_lock: &ImageCacheLock,
    allow_unsigned: bool,
) -> Result<LockedBaseImage, SandboxError> {
    let image_dir = ctx.paths.image_dir();
    recover_interrupted_image_publish(&image_dir, img_lock);
    if let Some(pre) = preverified
        && image_layout_usable(pre, allow_unsigned, ctx.prefer_telemetry)
    {
        let legacy_lock = lock_legacy_if_backing(ctx.paths, &image_dir, pre, ctx.cancelled)?;
        let hit = ctx.cache.lock().unwrap().as_ref().filter(|snap| snap.matches_disk(pre, allow_unsigned)).cloned();
        if let Some(snapshot) = hit {
            if legacy_lock.is_none() {
                reclaim_verified_owned_backup(&image_dir);
            }
            return Ok(LockedBaseImage { snapshot, _legacy_lock: legacy_lock });
        }
    }
    let locked = resolve_base_image_locked_with_policy(ctx, on_progress, img_lock, allow_unsigned)?;
    *ctx.cache.lock().unwrap() = Some(locked.snapshot.clone());
    Ok(locked)
}

fn resolve_base_image_locked_with_policy(
    ctx: ImageResolveCtx<'_>,
    on_progress: &mut dyn FnMut(SandboxProgress),
    img_lock: &ImageCacheLock,
    allow_unsigned: bool,
) -> Result<LockedBaseImage, SandboxError> {
    let image_dir = ctx.paths.image_dir();
    recover_interrupted_image_publish(&image_dir, img_lock);
    match inspect_base_image_verified(&image_dir, allow_unsigned) {
        VerifiedImageStatus::Ready(snapshot)
            if image_layout_usable(&snapshot.layout, allow_unsigned, ctx.prefer_telemetry) =>
        {
            reclaim_verified_owned_backup(&image_dir);
            return Ok(LockedBaseImage { snapshot: *snapshot, _legacy_lock: None });
        }
        VerifiedImageStatus::Corrupt(why) => return Err(SandboxError::ImageCorrupt(why)),
        VerifiedImageStatus::Ready(_) | VerifiedImageStatus::Missing(_) => {}
    }
    if let Some(locked) =
        try_resolve_legacy_base_image(&image_dir, ctx.paths, ctx.cancelled, allow_unsigned, ctx.prefer_telemetry)?
    {
        return Ok(locked);
    }
    let require_telemetry = ctx.prefer_telemetry && !allow_unsigned;
    let snapshot = download_signed_image_locked(&image_dir, ctx.cancelled, on_progress, img_lock, require_telemetry)?;
    Ok(LockedBaseImage { snapshot, _legacy_lock: None })
}

fn try_resolve_legacy_base_image(
    primary_dir: &Path,
    paths: &SandboxPaths,
    cancelled: &AtomicBool,
    allow_unsigned: bool,
    prefer_telemetry: bool,
) -> Result<Option<LockedBaseImage>, SandboxError> {
    let Some(legacy) = paths.legacy_image_dir() else { return Ok(None) };
    if !legacy_cache_present(&legacy) {
        return Ok(None);
    }
    let legacy_lock = lock_legacy_dir(paths, primary_dir, &legacy, cancelled)?;
    match inspect_base_image_verified(&legacy, allow_unsigned) {
        VerifiedImageStatus::Ready(snapshot)
            if image_layout_usable(&snapshot.layout, allow_unsigned, prefer_telemetry) =>
        {
            Ok(Some(LockedBaseImage { snapshot: *snapshot, _legacy_lock: legacy_lock }))
        }
        _ => Ok(None),
    }
}

fn legacy_cache_present(legacy: &Path) -> bool {
    fs::symlink_metadata(legacy).is_ok() || fs::symlink_metadata(image_backup_path(legacy)).is_ok()
}

pub(crate) fn image_layout_usable(layout: &BaseImageLayout, allow_unsigned: bool, prefer_telemetry: bool) -> bool {
    if prefer_telemetry && !allow_unsigned {
        base_image_supports_balloon_telemetry(&layout.version)
    } else {
        base_image_is_current(&layout.version) || allow_unsigned
    }
}

fn lock_legacy_dir(
    paths: &SandboxPaths,
    primary: &Path,
    legacy: &Path,
    cancelled: &AtomicBool,
) -> Result<Option<ImageCacheLock>, SandboxError> {
    paths.ensure_not_real_user_image_cache(legacy)?;
    if same_parent_dir(primary, legacy) {
        return Ok(None);
    }
    let lock = acquire_image_cache_lock(legacy, cancelled)?;
    recover_interrupted_image_publish(legacy, &lock);
    Ok(Some(lock))
}

fn lock_legacy_if_backing(
    paths: &SandboxPaths,
    primary: &Path,
    pre: &BaseImageLayout,
    cancelled: &AtomicBool,
) -> Result<Option<ImageCacheLock>, SandboxError> {
    let Some(pre_dir) = pre.kernel.parent() else { return Ok(None) };
    lock_legacy_dir(paths, primary, pre_dir, cancelled)
}

fn same_parent_dir(a: &Path, b: &Path) -> bool {
    let (pa, pb) = (a.parent().unwrap_or(a), b.parent().unwrap_or(b));
    pa == pb || matches!((fs::canonicalize(pa), fs::canonicalize(pb)), (Ok(ca), Ok(cb)) if ca == cb)
}

/// Create an exclusive staging directory marked as owned by `image_dir`.
pub(crate) fn create_unique_staging_dir(image_dir: &Path, _lock: &ImageCacheLock) -> Result<PathBuf, SandboxError> {
    let parent = image_dir.parent().unwrap_or(image_dir);
    let owner = expected_staging_owner(image_dir);
    let pid = std::process::id();
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    for attempt in 0u32..1024 {
        let candidate = parent.join(format!("{STAGING_PREFIX}{pid}-{nanos}-{attempt}"));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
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

/// Verify `dir` is a regular directory containing only known Yori image files.
pub(crate) fn ensure_safe_image_target(image_dir: &Path) -> Result<(), SandboxError> {
    ensure_known_image_files(image_dir, false)
}

fn ensure_known_image_files(dir: &Path, allow_staging_marker: bool) -> Result<(), SandboxError> {
    let meta = match fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(SandboxError::Io(format!("stat {}: {e}", dir.display()))),
    };
    if !meta.is_dir() {
        return Err(SandboxError::Config(format!(
            "image target {} must be a regular directory, not a symlink or file",
            dir.display()
        )));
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

fn is_allowed_image_entry(name: &std::ffi::OsStr, allow_owner_markers: bool) -> bool {
    [IMAGE_MANIFEST_FILE, IMAGE_MANIFEST_SIG_FILE, KERNEL_IMAGE_FILE, INITRD_IMAGE_FILE, ROOTFS_IMAGE_FILE]
        .iter()
        .any(|k| name == *k)
        || (allow_owner_markers && (name == STAGING_OWNER_MARKER || name == BACKUP_OWNER_MARKER))
}

/// Restore an interrupted backup and reclaim abandoned owned staging dirs.
pub(crate) fn recover_interrupted_image_publish(image_dir: &Path, _lock: &ImageCacheLock) {
    let _ = fs::remove_file(image_marker_tmp_path(image_dir));
    restore_interrupted_backup(image_dir);
    remove_leftover_owner_markers(image_dir);
    cleanup_abandoned_staging_dirs(image_dir, None);
}

fn remove_leftover_owner_markers(image_dir: &Path) {
    let owner = expected_staging_owner(image_dir);
    let mut removed = false;
    for marker_name in [STAGING_OWNER_MARKER, BACKUP_OWNER_MARKER] {
        let marker = image_dir.join(marker_name);
        if fs::symlink_metadata(&marker).is_ok_and(|m| m.is_file())
            && fs::read_to_string(&marker).is_ok_and(|s| s == owner)
        {
            let _ = fs::remove_file(&marker);
            removed = true;
        }
    }
    if removed {
        let _ = crate::config::sync_dir(image_dir);
    }
}

fn is_owned_backup_dir(backup: &Path, image_dir: &Path) -> bool {
    if !fs::symlink_metadata(backup).is_ok_and(|m| m.is_dir()) {
        return false;
    }
    let marker = backup.join(BACKUP_OWNER_MARKER);
    fs::symlink_metadata(&marker).is_ok_and(|m| m.is_file())
        && fs::read_to_string(&marker).is_ok_and(|s| s == expected_staging_owner(image_dir))
        && ensure_known_image_files(backup, true).is_ok()
}

fn reclaim_verified_owned_backup(image_dir: &Path) {
    let backup = image_backup_path(image_dir);
    if is_owned_backup_dir(&backup, image_dir) {
        let _ = fs::remove_dir_all(&backup);
        let _ = sync_parent_dir(image_dir);
    }
}

fn restore_interrupted_backup(image_dir: &Path) {
    let backup = image_backup_path(image_dir);
    if !image_dir.exists() && is_owned_backup_dir(&backup, image_dir) {
        let _ = fs::rename(&backup, image_dir);
        remove_leftover_owner_markers(image_dir);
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
            || !is_staging_dir_name(&entry.file_name())
            || canon_target.as_ref().is_some_and(|t| fs::canonicalize(&path).ok().as_ref() == Some(t))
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

use crate::image_lock::{
    expected_staging_owner, image_backup_path, image_marker_tmp_path, install_synced_marker_atomic, sync_parent_dir,
};

pub(crate) fn publish_staging_dir(
    staging: &Path,
    image_dir: &Path,
    _lock: &ImageCacheLock,
) -> Result<VerifiedImageSnapshot, SandboxError> {
    restore_interrupted_backup(image_dir);
    let backup = image_backup_path(image_dir);
    let had_existing = move_existing_image_to_backup(image_dir, &backup)?;
    if let Err(e) = fs::rename(staging, image_dir) {
        restore_backup_if_absent(had_existing, &backup, image_dir);
        return Err(SandboxError::Io(format!("publish sandbox image: {e}")));
    }
    sync_parent_dir(image_dir)?;
    remove_leftover_owner_markers(image_dir);
    match inspect_base_image_verified(image_dir, false) {
        VerifiedImageStatus::Ready(snapshot) => {
            if had_existing && is_owned_backup_dir(&backup, image_dir) {
                let _ = fs::remove_dir_all(&backup);
                let _ = sync_parent_dir(image_dir);
            }
            Ok(*snapshot)
        }
        VerifiedImageStatus::Missing(msg) | VerifiedImageStatus::Corrupt(msg) => {
            rollback_published_image(had_existing, &backup, image_dir);
            Err(SandboxError::ImageCorrupt(msg))
        }
    }
}

pub(crate) fn restore_backup_if_absent(had_existing: bool, backup: &Path, image_dir: &Path) {
    if had_existing
        && is_owned_backup_dir(backup, image_dir)
        && matches!(fs::symlink_metadata(image_dir), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
    {
        let _ = fs::rename(backup, image_dir);
        remove_leftover_owner_markers(image_dir);
        let _ = sync_parent_dir(image_dir);
    }
}

fn rollback_published_image(had_existing: bool, backup: &Path, image_dir: &Path) {
    if had_existing && is_owned_backup_dir(backup, image_dir) && ensure_safe_image_target(image_dir).is_ok() {
        let _ = fs::remove_dir_all(image_dir);
        restore_backup_if_absent(had_existing, backup, image_dir);
    }
}

fn clear_existing_owned_backup(image_dir: &Path, backup: &Path) -> Result<(), SandboxError> {
    if fs::symlink_metadata(backup).is_err() {
        return Ok(());
    }
    if !is_owned_backup_dir(backup, image_dir) {
        return Err(SandboxError::Config(format!("refusing to delete unowned backup {}", backup.display())));
    }
    fs::remove_dir_all(backup).map_err(|e| SandboxError::Io(format!("clear stale image backup: {e}")))
}

fn move_existing_image_to_backup(image_dir: &Path, backup: &Path) -> Result<bool, SandboxError> {
    clear_existing_owned_backup(image_dir, backup)?;
    match fs::symlink_metadata(image_dir) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(SandboxError::Io(format!("stat {}: {e}", image_dir.display()))),
    }
    ensure_safe_image_target(image_dir)?;
    let (marker, tmp) = (image_dir.join(BACKUP_OWNER_MARKER), image_marker_tmp_path(image_dir));
    install_synced_marker_atomic(&marker, &tmp, expected_staging_owner(image_dir).as_bytes())?;
    crate::config::sync_dir(image_dir)?;
    if let Err(e) = fs::rename(image_dir, backup) {
        let _ = fs::remove_file(&marker);
        return Err(SandboxError::Io(format!("backup existing image dir: {e}")));
    }
    sync_parent_dir(image_dir)?;
    Ok(true)
}
