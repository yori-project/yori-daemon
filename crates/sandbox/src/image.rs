//! Base Linux ARM64 image verification, APFS CoW disk cloning, and seed staging.

use crate::config::SandboxConfig;
use crate::mounts::is_safe_guest_name;
use crate::provider::SandboxError;
pub(crate) use crate::seed::verify_image_supports_seed_keys;
pub use crate::seed::{GuestSeedConfig, check_image_supports_host_key, stage_seed_dir, stage_seed_dir_in};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Manifest file describing a verified base sandbox image.
pub const IMAGE_MANIFEST_FILE: &str = "manifest.json";
/// Detached minisign signature file authenticating `manifest.json`.
pub const IMAGE_MANIFEST_SIG_FILE: &str = "manifest.json.minisig";
/// Required trusted comment prefix on signed sandbox image manifests.
pub const MANIFEST_COMMENT_PREFIX: &str = "yori-sandbox-manifest:";
/// Explicit dev opt-in to accept unsigned locally built base images.
pub const ALLOW_UNSIGNED_ENV: &str = "YORI_SANDBOX_ALLOW_UNSIGNED";
/// Minimum base image version carrying user-local `yori` and vsock clock sync
/// (`0.3.0-debian12` adds `/proc/meminfo` balloon stats and host-key retirement).
pub const MIN_BASE_IMAGE_VERSION: &str = "0.2.0-debian12";

/// Digests and filenames of a verified Linux ARM64 base image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageManifest {
    pub version: String,
    pub arch: String,
    pub kernel: String,
    pub kernel_sha256: String,
    pub initrd: String,
    pub initrd_sha256: String,
    pub rootfs: String,
    pub rootfs_sha256: String,
}

/// Resolved host paths to a base image's files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseImageLayout {
    pub version: String,
    pub kernel: PathBuf,
    pub initrd: PathBuf,
    pub rootfs: PathBuf,
}

/// Result of inspecting the host base image directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageStatus {
    Ready(BaseImageLayout),
    Missing(String),
    Corrupt(String),
}

/// Lightweight base image check for routine `status()` queries: authenticates
/// `manifest.json` and checks file presence without hashing the 2 GiB rootfs.
pub fn inspect_base_image_quick(image_dir: &Path) -> ImageStatus {
    inspect_with_mode(image_dir, false, allow_unsigned_dev_images())
}

/// Full base image verification run immediately before booting or cloning:
/// authenticates `manifest.json` with minisign (unless dev opt-in is set) AND
/// checks SHA-256 digests of `vmlinux`, `initrd.img`, and `rootfs.img`.
pub fn inspect_base_image(image_dir: &Path) -> ImageStatus {
    inspect_base_image_with_policy(image_dir, allow_unsigned_dev_images())
}

pub(crate) fn inspect_base_image_with_policy(image_dir: &Path, allow_unsigned: bool) -> ImageStatus {
    inspect_with_mode(image_dir, true, allow_unsigned)
}

fn inspect_with_mode(image_dir: &Path, hash_files: bool, allow_unsigned: bool) -> ImageStatus {
    let manifest_path = image_dir.join(IMAGE_MANIFEST_FILE);
    let raw = match fs::read(&manifest_path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return ImageStatus::Missing(format!("base sandbox image not installed at {}", image_dir.display()));
        }
        Err(e) => return ImageStatus::Corrupt(format!("could not read {}: {e}", manifest_path.display())),
    };
    if let Err(why) = verify_manifest_signature(image_dir, &raw, allow_unsigned) {
        return ImageStatus::Corrupt(why);
    }
    let manifest: ImageManifest = match serde_json::from_slice(&raw) {
        Ok(m) => m,
        Err(e) => return ImageStatus::Corrupt(format!("invalid image manifest: {e}")),
    };
    validate_manifest_files(image_dir, &manifest, hash_files)
}

fn verify_manifest_signature(image_dir: &Path, raw_manifest: &[u8], allow_unsigned: bool) -> Result<(), String> {
    if allow_unsigned {
        return Ok(());
    }
    let sig_path = image_dir.join(IMAGE_MANIFEST_SIG_FILE);
    let sig = fs::read_to_string(&sig_path)
        .map_err(|_| format!("unsigned sandbox image manifest (missing {})", sig_path.display()))?;
    let key = yori_release::built_in_key().map_err(|e| format!("release signing key unavailable: {e}"))?;
    let comment = yori_release::verify_detached(&key, raw_manifest, &sig)
        .map_err(|e| format!("sandbox image manifest signature check failed: {e}"))?;
    if !comment.starts_with(MANIFEST_COMMENT_PREFIX) {
        return Err("sandbox image manifest signature has unexpected trusted comment".into());
    }
    Ok(())
}

pub(crate) fn allow_unsigned_dev_images() -> bool {
    std::env::var(ALLOW_UNSIGNED_ENV)
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

/// Returns true when a base image manifest version meets [`MIN_BASE_IMAGE_VERSION`]
/// (comparing the leading `major.minor.patch` prefix before any `-suffix`).
pub fn base_image_is_current(version: &str) -> bool {
    parse_semver_prefix(version) >= parse_semver_prefix(MIN_BASE_IMAGE_VERSION)
}

fn parse_semver_prefix(version: &str) -> Option<(u64, u64, u64)> {
    let core = version.trim().trim_start_matches('v').split('-').next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

fn validate_manifest_files(image_dir: &Path, manifest: &ImageManifest, hash_files: bool) -> ImageStatus {
    if manifest.arch != "aarch64" {
        return ImageStatus::Corrupt(format!("unexpected image arch '{}'", manifest.arch));
    }
    for name in [&manifest.kernel, &manifest.initrd, &manifest.rootfs] {
        if !is_safe_guest_name(name) {
            return ImageStatus::Corrupt(format!("unsafe manifest file name '{name}'"));
        }
    }
    let kernel = image_dir.join(&manifest.kernel);
    let initrd = image_dir.join(&manifest.initrd);
    let rootfs = image_dir.join(&manifest.rootfs);
    for (label, path, expected) in [
        ("kernel", &kernel, &manifest.kernel_sha256),
        ("initrd", &initrd, &manifest.initrd_sha256),
        ("rootfs", &rootfs, &manifest.rootfs_sha256),
    ] {
        if !path.is_file() {
            return ImageStatus::Missing(format!("{label} missing ({})", path.display()));
        }
        if hash_files {
            match sha256_file(path) {
                Ok(actual) if actual.eq_ignore_ascii_case(expected) => {}
                Ok(actual) => {
                    return ImageStatus::Corrupt(format!("{label} digest mismatch: expected {expected}, got {actual}"));
                }
                Err(e) => return ImageStatus::Corrupt(format!("could not read {label}: {e}")),
            }
        }
    }
    ImageStatus::Ready(BaseImageLayout { version: manifest.version.clone(), kernel, initrd, rootfs })
}

/// Compute lowercase hex SHA-256 of a file in streaming 64 KiB chunks.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

/// Compute a stable SHA-256 fingerprint of boot-time config fields.
pub fn boot_config_hash(config: &SandboxConfig) -> String {
    let mut hasher = Sha256::new();
    let mounts: Vec<(&Path, &str)> =
        config.mounts.iter().map(|m| (m.host_path.as_path(), m.guest_name.as_str())).collect();
    let eff = crate::resources::resolve_resources(config, crate::resources::detect_host_resources());
    let payload = serde_json::json!({
        "name": config.name,
        "network": config.network,
        "resource_mode": config.resource_mode,
        "cpus": eff.cpus,
        "memory_mib": eff.memory_mib,
        "dynamic_memory": eff.dynamic_memory,
        "disk_gib": config.disk_gib,
        "rosetta": config.rosetta,
        "mounts": mounts,
    });
    hasher.update(payload.to_string().as_bytes());
    hex_lower(&hasher.finalize())
}

/// Ensure the mutable VM disk exists; if missing, clone `base_rootfs` using
/// APFS `clonefile` on macOS (falling back to regular copy) and grow sparse
/// ceiling to `disk_gib`. If the disk already exists, grow it when `disk_gib`
/// increases (guest init runs `resize2fs`) and refuse shrinking without reset.
pub fn ensure_instance_disk(base_rootfs: &Path, disk_path: &Path, disk_gib: u64) -> Result<(), SandboxError> {
    let target_bytes = disk_gib * 1024 * 1024 * 1024;
    if disk_path.is_file() {
        return resize_existing_disk(disk_path, target_bytes, disk_gib);
    }
    if let Some(parent) = disk_path.parent() {
        create_private_dir(parent)?;
    }
    let tmp = disk_path.with_extension("img.tmp");
    let _ = fs::remove_file(&tmp);
    cow_clone_file(base_rootfs, &tmp)?;
    let current_bytes = fs::metadata(&tmp).map_err(|e| SandboxError::Io(format!("stat cloned disk: {e}")))?.len();
    if target_bytes > current_bytes {
        grow_sparse_file(&tmp, target_bytes, disk_gib)?;
    }
    fs::rename(&tmp, disk_path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        SandboxError::Io(format!("publish disk image: {e}"))
    })
}

/// Verify an existing VM disk is not larger than `disk_gib` without mutating it.
pub fn check_existing_disk_size(disk_path: &Path, disk_gib: u64) -> Result<(), SandboxError> {
    if !disk_path.is_file() {
        return Ok(());
    }
    let current = fs::metadata(disk_path).map_err(|e| SandboxError::Io(format!("stat existing disk: {e}")))?.len();
    if disk_gib * 1024 * 1024 * 1024 < current {
        let current_gib = current.div_ceil(1024 * 1024 * 1024);
        return Err(SandboxError::Config(format!(
            "cannot shrink existing sandbox disk from {current_gib} GiB to {disk_gib} GiB; use Reset disk to recreate"
        )));
    }
    Ok(())
}

fn resize_existing_disk(disk_path: &Path, target_bytes: u64, disk_gib: u64) -> Result<(), SandboxError> {
    check_existing_disk_size(disk_path, disk_gib)?;
    let current = fs::metadata(disk_path).map_err(|e| SandboxError::Io(format!("stat existing disk: {e}")))?.len();
    if target_bytes > current {
        grow_sparse_file(disk_path, target_bytes, disk_gib)?;
    }
    Ok(())
}

fn grow_sparse_file(path: &Path, target_bytes: u64, disk_gib: u64) -> Result<(), SandboxError> {
    let f = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(|e| SandboxError::Io(format!("open disk {}: {e}", path.display())))?;
    f.set_len(target_bytes).map_err(|e| SandboxError::Io(format!("resize sparse disk to {disk_gib} GiB: {e}")))
}

/// Check whether a verified base image version includes v0.3.0 guest host-key retirement.
pub fn base_image_supports_key_retirement(version: &str) -> bool {
    parse_semver_prefix(version).is_some_and(|v| v >= (0, 3, 0))
}

/// Pin verified `vmlinux` and `initrd.img` into `instance_dir/boot/` using
/// CoW clone so concurrent image repairs cannot swap files before `yori-vm`
/// boots. Caller must hold `ImageCacheLock`.
pub(crate) fn pin_boot_image_files(
    instance_dir: &Path,
    image: &BaseImageLayout,
) -> Result<(PathBuf, PathBuf), SandboxError> {
    let boot_dir = instance_dir.join("boot");
    ensure_unredirected_boot_dir(&boot_dir)?;
    create_private_dir(&boot_dir)?;
    let kernel = pin_single_boot_file(&image.kernel, &boot_dir, "vmlinux")?;
    let initrd = pin_single_boot_file(&image.initrd, &boot_dir, "initrd.img")?;
    crate::config::sync_dir(&boot_dir)?;
    Ok((kernel, initrd))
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

fn pin_single_boot_file(src: &Path, boot_dir: &Path, name: &str) -> Result<PathBuf, SandboxError> {
    let tmp = boot_dir.join(format!(".{name}.tmp.{}", std::process::id()));
    let dst = boot_dir.join(name);
    for path in [&dst, &tmp] {
        if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(SandboxError::Config(format!(
                "refusing to write symlinked boot image path {}",
                path.display()
            )));
        }
    }
    let _ = fs::remove_file(&tmp);
    cow_clone_file(src, &tmp)?;
    fs::rename(&tmp, &dst).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        SandboxError::Io(format!("pin {name} at {}: {e}", dst.display()))
    })?;
    Ok(dst)
}

/// Create a directory with mode `0700` on Unix.
pub fn create_private_dir(path: &Path) -> Result<(), SandboxError> {
    fs::create_dir_all(path).map_err(|e| SandboxError::Io(format!("create directory {}: {e}", path.display())))?;
    #[cfg(unix)]
    fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .map_err(|e| SandboxError::Io(format!("chmod {}: {e}", path.display())))?;
    Ok(())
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

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// File metadata stamp used under [`crate::image_publish::ImageCacheLock`] to
/// confirm a recently SHA-256-verified base image has not been replaced on disk
/// before launch, avoiding a duplicate 1.5 GiB rootfs re-hash on cold starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VerifiedImageSnapshot {
    pub layout: BaseImageLayout,
    stamps: [FileStamp; 3],
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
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
        matches!(inspect_base_image_quick(dir), ImageStatus::Ready(q) if q == *expected)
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

#[cfg(test)]
#[path = "image_tests.rs"]
mod tests;
