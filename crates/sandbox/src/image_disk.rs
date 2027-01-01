//! Mutable VM disk image creation/sizing, symlink-safe boot file pinning,
//! and non-mutating preflight validation of per-generation launch paths.

use crate::config::SandboxPaths;
use crate::image::{BaseImageLayout, FileStamp, ImageDigests, create_private_dir, sha256_file};
use crate::provider::SandboxError;
use std::fs;
use std::path::{Path, PathBuf};

/// Ensure the mutable VM disk exists; if missing, clone `base_rootfs` using
/// APFS `clonefile` on macOS (falling back to regular copy) and grow sparse
/// ceiling to `disk_gib`. Rejects symlinked or non-regular disk paths.
pub fn ensure_instance_disk(base_rootfs: &Path, disk_path: &Path, disk_gib: u64) -> Result<(), SandboxError> {
    ensure_instance_disk_verified(base_rootfs, disk_path, disk_gib, None)
}

pub(crate) fn ensure_instance_disk_verified(
    base_rootfs: &Path,
    disk_path: &Path,
    disk_gib: u64,
    verified_rootfs: Option<(&FileStamp, &str)>,
) -> Result<(), SandboxError> {
    let target_bytes = disk_gib * 1024 * 1024 * 1024;
    if let Some(current) = inspect_regular_disk_len(disk_path)? {
        return resize_existing_disk(disk_path, current, target_bytes, disk_gib);
    }
    let tmp = prepare_temp_disk_path(disk_path)?;
    cow_clone_file(base_rootfs, &tmp)?;
    verify_cloned_rootfs(&tmp, verified_rootfs.map(|(_, sha)| sha))?;
    grow_cloned_disk_if_needed(&tmp, target_bytes, disk_gib)?;
    sync_disk_file(&tmp)?;
    fs::rename(&tmp, disk_path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        SandboxError::Io(format!("publish disk image: {e}"))
    })?;
    if let Some(parent) = disk_path.parent() {
        crate::config::sync_dir(parent)?;
    }
    Ok(())
}

fn sync_disk_file(tmp: &Path) -> Result<(), SandboxError> {
    fs::File::open(tmp).and_then(|f| f.sync_all()).map_err(|e| {
        let _ = fs::remove_file(tmp);
        SandboxError::Io(format!("sync new disk image: {e}"))
    })
}

fn prepare_temp_disk_path(disk_path: &Path) -> Result<PathBuf, SandboxError> {
    if let Some(parent) = disk_path.parent() {
        create_private_dir(parent)?;
    }
    let tmp = disk_path.with_extension("img.tmp");
    if fs::symlink_metadata(&tmp).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(SandboxError::Config(format!("refusing to write symlinked temp disk {}", tmp.display())));
    }
    let _ = fs::remove_file(&tmp);
    Ok(tmp)
}

fn grow_cloned_disk_if_needed(tmp: &Path, target_bytes: u64, disk_gib: u64) -> Result<(), SandboxError> {
    let current_bytes = fs::metadata(tmp).map_err(|e| SandboxError::Io(format!("stat cloned disk: {e}")))?.len();
    if target_bytes > current_bytes {
        grow_sparse_file(tmp, target_bytes, disk_gib)?;
    }
    Ok(())
}

fn verify_cloned_rootfs(tmp: &Path, expected_sha: Option<&str>) -> Result<(), SandboxError> {
    let Some(want_sha) = expected_sha else { return Ok(()) };
    let actual = sha256_file(tmp).map_err(|e| {
        let _ = fs::remove_file(tmp);
        SandboxError::Io(format!("verify cloned rootfs: {e}"))
    })?;
    if !actual.eq_ignore_ascii_case(want_sha) {
        let _ = fs::remove_file(tmp);
        return Err(SandboxError::ImageCorrupt(format!(
            "base rootfs changed before disk clone completed (expected {want_sha}, got {actual})"
        )));
    }
    Ok(())
}

/// Verify an existing VM disk is a regular (non-symlink) file and not larger
/// than `disk_gib` without mutating it.
pub fn check_existing_disk_size(disk_path: &Path, disk_gib: u64) -> Result<(), SandboxError> {
    let Some(current) = inspect_regular_disk_len(disk_path)? else {
        return Ok(());
    };
    if disk_gib * 1024 * 1024 * 1024 < current {
        let current_gib = current.div_ceil(1024 * 1024 * 1024);
        return Err(SandboxError::Config(format!(
            "cannot shrink existing sandbox disk from {current_gib} GiB to {disk_gib} GiB; use Reset disk to recreate"
        )));
    }
    Ok(())
}

/// Validate `disk.img`, `boot/`, supervisor output files, and `seed/` inside
/// `instance_dir` without mutating disk state (used by Start and Restart
/// preflights before stopping a running VM).
pub fn validate_launch_paths_readonly(instance_dir: &Path, disk_gib: Option<u64>) -> Result<(), SandboxError> {
    let disk = SandboxPaths::disk_image_in(instance_dir);
    match disk_gib {
        Some(gib) => check_existing_disk_size(&disk, gib)?,
        None => {
            let _ = inspect_regular_disk_len(&disk)?;
        }
    }
    validate_boot_dir_readonly(instance_dir)?;
    for name in ["launch.json", "startup.err", "console.log"] {
        ensure_regular_or_missing_launch_file(&instance_dir.join(name))?;
    }
    crate::seed::validate_seed_dir_readonly(&SandboxPaths::seed_dir_in(instance_dir))
}

fn ensure_regular_or_missing_launch_file(path: &Path) -> Result<(), SandboxError> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_file() => Ok(()),
        Ok(_) => Err(SandboxError::Config(format!(
            "refusing to write non-regular or symlinked sandbox launch file {}",
            path.display()
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(SandboxError::Io(format!("inspect {}: {e}", path.display()))),
    }
}

/// Non-mutating check that `instance_dir/boot` (if present) and its kernel/initrd
/// entries are regular files (never symlinks, directories, or unreadable entries).
pub(crate) fn validate_boot_dir_readonly(instance_dir: &Path) -> Result<(), SandboxError> {
    let boot_dir = instance_dir.join("boot");
    ensure_unredirected_boot_dir(&boot_dir)?;
    for name in ["vmlinux", "initrd.img"] {
        ensure_regular_or_missing_boot_file(&boot_dir.join(name))?;
    }
    Ok(())
}

fn ensure_regular_or_missing_boot_file(path: &Path) -> Result<(), SandboxError> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_file() => Ok(()),
        Ok(_) => Err(SandboxError::Config(format!(
            "refusing to write non-regular or symlinked boot image path {}",
            path.display()
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(SandboxError::Io(format!("inspect {}: {e}", path.display()))),
    }
}

/// Pin verified `vmlinux` and `initrd.img` into `instance_dir/boot/` using
/// CoW clone so concurrent image repairs cannot swap files before `yori-vm`
/// boots. Caller must hold `ImageCacheLock`.
pub(crate) fn pin_boot_image_files(
    instance_dir: &Path,
    image: &BaseImageLayout,
    digests: Option<&ImageDigests>,
) -> Result<(PathBuf, PathBuf), SandboxError> {
    let boot_dir = instance_dir.join("boot");
    ensure_unredirected_boot_dir(&boot_dir)?;
    create_private_dir(&boot_dir)?;
    let kernel = pin_single_boot_file(&image.kernel, &boot_dir, "vmlinux", digests.map(|d| d.kernel_sha256.as_str()))?;
    let initrd =
        pin_single_boot_file(&image.initrd, &boot_dir, "initrd.img", digests.map(|d| d.initrd_sha256.as_str()))?;
    crate::config::sync_dir(&boot_dir)?;
    Ok((kernel, initrd))
}

fn inspect_regular_disk_len(disk_path: &Path) -> Result<Option<u64>, SandboxError> {
    match fs::symlink_metadata(disk_path) {
        Ok(meta) if meta.file_type().is_file() => Ok(Some(meta.len())),
        Ok(_) => Err(SandboxError::Config(format!(
            "refusing to use symlinked or non-regular sandbox disk image {}",
            disk_path.display()
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(SandboxError::Io(format!("stat existing disk {}: {e}", disk_path.display()))),
    }
}

fn resize_existing_disk(disk_path: &Path, current: u64, target_bytes: u64, disk_gib: u64) -> Result<(), SandboxError> {
    check_existing_disk_size(disk_path, disk_gib)?;
    if target_bytes > current {
        grow_sparse_file(disk_path, target_bytes, disk_gib)?;
    }
    Ok(())
}

fn grow_sparse_file(path: &Path, target_bytes: u64, disk_gib: u64) -> Result<(), SandboxError> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let f = opts.open(path).map_err(|e| SandboxError::Io(format!("open disk {}: {e}", path.display())))?;
    f.set_len(target_bytes).map_err(|e| SandboxError::Io(format!("resize sparse disk to {disk_gib} GiB: {e}")))
}

fn ensure_unredirected_boot_dir(boot_dir: &Path) -> Result<(), SandboxError> {
    match fs::symlink_metadata(boot_dir) {
        Ok(meta) if meta.file_type().is_dir() => Ok(()),
        Ok(_) => Err(SandboxError::Config(format!(
            "refusing to pin boot image into symlinked or non-directory path {}",
            boot_dir.display()
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(SandboxError::Io(format!("inspect {}: {e}", boot_dir.display()))),
    }
}

fn pin_single_boot_file(
    src: &Path,
    boot_dir: &Path,
    name: &str,
    expected_sha: Option<&str>,
) -> Result<PathBuf, SandboxError> {
    let tmp = boot_dir.join(format!(".{name}.tmp.{}", std::process::id()));
    let dst = boot_dir.join(name);
    ensure_regular_or_missing_boot_file(&dst)?;
    ensure_regular_or_missing_boot_file(&tmp)?;
    let _ = fs::remove_file(&tmp);
    cow_clone_file(src, &tmp)?;
    if let Some(want) = expected_sha {
        let actual = sha256_file(&tmp).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            SandboxError::Io(format!("verify pinned {name}: {e}"))
        })?;
        if !actual.eq_ignore_ascii_case(want) {
            let _ = fs::remove_file(&tmp);
            return Err(SandboxError::ImageCorrupt(format!(
                "pinned {name} digest mismatch (expected {want}, got {actual})"
            )));
        }
    }
    fs::rename(&tmp, &dst).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        SandboxError::Io(format!("pin {name} at {}: {e}", dst.display()))
    })?;
    Ok(dst)
}

fn cow_clone_file(src: &Path, dst: &Path) -> Result<(), SandboxError> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        unsafe extern "C" {
            fn clonefile(src: *const libc::c_char, dst: *const libc::c_char, flags: u32) -> libc::c_int;
        }
        if let (Ok(c_src), Ok(c_dst)) =
            (CString::new(src.as_os_str().as_bytes()), CString::new(dst.as_os_str().as_bytes()))
            && unsafe { clonefile(c_src.as_ptr(), c_dst.as_ptr(), 0) } == 0
        {
            return Ok(());
        }
    }
    fs::copy(src, dst)
        .map(|_| ())
        .map_err(|e| SandboxError::Io(format!("clone {} to {}: {e}", src.display(), dst.display())))
}
