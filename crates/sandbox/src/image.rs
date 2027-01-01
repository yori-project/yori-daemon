//! Base Linux ARM64 image verification, APFS CoW disk cloning, and seed staging.

use crate::config::SandboxConfig;
pub(crate) use crate::image_disk::pin_boot_image_files;
pub use crate::image_disk::{check_existing_disk_size, ensure_instance_disk, validate_launch_paths_readonly};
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
pub const IMAGE_MANIFEST_SIG_FILE: &str = "manifest.json.minisig";
pub(crate) const KERNEL_IMAGE_FILE: &str = "vmlinux";
pub(crate) const INITRD_IMAGE_FILE: &str = "initrd.img";
pub(crate) const ROOTFS_IMAGE_FILE: &str = "rootfs.img";
pub const MANIFEST_COMMENT_PREFIX: &str = "yori-sandbox-manifest:";
pub const ALLOW_UNSIGNED_ENV: &str = "YORI_SANDBOX_ALLOW_UNSIGNED";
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

/// Lightweight base image check for routine `status()` queries.
pub fn inspect_base_image_quick(image_dir: &Path) -> ImageStatus {
    inspect_with_mode(image_dir, false, allow_unsigned_dev_images())
}
/// Full base image verification (minisign + SHA-256) run before booting or cloning.
pub fn inspect_base_image(image_dir: &Path) -> ImageStatus {
    inspect_base_image_with_policy(image_dir, allow_unsigned_dev_images())
}
pub(crate) fn inspect_base_image_with_policy(image_dir: &Path, allow_unsigned: bool) -> ImageStatus {
    match inspect_base_image_verified(image_dir, allow_unsigned) {
        VerifiedImageStatus::Ready(snap) => ImageStatus::Ready(snap.layout),
        VerifiedImageStatus::Missing(why) => ImageStatus::Missing(why),
        VerifiedImageStatus::Corrupt(why) => ImageStatus::Corrupt(why),
    }
}
/// Verified image status binding `BaseImageLayout` to hashed file stamps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum VerifiedImageStatus {
    Ready(Box<VerifiedImageSnapshot>),
    Missing(String),
    Corrupt(String),
}

pub(crate) fn inspect_base_image_verified(image_dir: &Path, allow_unsigned: bool) -> VerifiedImageStatus {
    let (manifest_path, sig_path) = (image_dir.join(IMAGE_MANIFEST_FILE), image_dir.join(IMAGE_MANIFEST_SIG_FILE));
    let manifest_stamp = file_stamp(&manifest_path);
    let sig_stamp = (!allow_unsigned).then(|| file_stamp(&sig_path)).flatten();
    let manifest = match load_and_verify_manifest(image_dir, allow_unsigned) {
        Ok(m) => m,
        Err(status) => return status,
    };
    let snap = match validate_manifest_files_verified(image_dir, &manifest) {
        Ok(s) => s,
        Err(status) => return status,
    };
    if manifest_stamp.is_none() || file_stamp(&manifest_path) != manifest_stamp {
        return VerifiedImageStatus::Corrupt("image manifest changed on disk during verification".into());
    }
    if !allow_unsigned && (sig_stamp.is_none() || file_stamp(&sig_path) != sig_stamp) {
        return VerifiedImageStatus::Corrupt("image manifest signature changed on disk during verification".into());
    }
    VerifiedImageStatus::Ready(Box::new(snap))
}

fn inspect_with_mode(image_dir: &Path, hash_files: bool, allow_unsigned: bool) -> ImageStatus {
    if hash_files {
        return inspect_base_image_with_policy(image_dir, allow_unsigned);
    }
    inspect_quick_with_digests(image_dir, allow_unsigned)
        .map_or_else(|status| status, |(layout, _)| ImageStatus::Ready(layout))
}

fn inspect_quick_with_digests(
    image_dir: &Path,
    allow_unsigned: bool,
) -> Result<(BaseImageLayout, ImageDigests), ImageStatus> {
    let manifest = load_and_verify_manifest(image_dir, allow_unsigned).map_err(|s| match s {
        VerifiedImageStatus::Missing(m) => ImageStatus::Missing(m),
        VerifiedImageStatus::Corrupt(m) => ImageStatus::Corrupt(m),
        VerifiedImageStatus::Ready(snap) => ImageStatus::Ready(snap.layout),
    })?;
    let (layout, digests) = resolve_manifest_paths(image_dir, &manifest).map_err(ImageStatus::Corrupt)?;
    for (label, path) in [("kernel", &layout.kernel), ("initrd", &layout.initrd), ("rootfs", &layout.rootfs)] {
        check_payload_regular_file(label, path)?;
    }
    Ok((layout, digests))
}

fn check_payload_regular_file(label: &str, path: &Path) -> Result<(), ImageStatus> {
    match fs::metadata(path) {
        Ok(m) if m.is_file() => Ok(()),
        Ok(_) => Err(ImageStatus::Corrupt(format!("{label} ({}) is not a regular file", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(ImageStatus::Missing(format!("{label} missing ({})", path.display())))
        }
        Err(e) => Err(ImageStatus::Corrupt(format!("cannot inspect {label} ({}): {e}", path.display()))),
    }
}

const MAX_CACHED_MANIFEST_BYTES: u64 = 64 * 1024;

fn load_and_verify_manifest(image_dir: &Path, allow_unsigned: bool) -> Result<ImageManifest, VerifiedImageStatus> {
    let manifest_path = image_dir.join(IMAGE_MANIFEST_FILE);
    let raw = match crate::paths::read_regular_bytes_bounded(&manifest_path, MAX_CACHED_MANIFEST_BYTES) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            return Err(VerifiedImageStatus::Missing(format!(
                "base sandbox image not installed at {}",
                image_dir.display()
            )));
        }
        Err(crate::paths::RegularReadError::Io(m) | crate::paths::RegularReadError::Malformed(m)) => {
            return Err(VerifiedImageStatus::Corrupt(m));
        }
    };
    if let Err(why) = verify_manifest_signature(image_dir, &raw, allow_unsigned) {
        return Err(VerifiedImageStatus::Corrupt(why));
    }
    serde_json::from_slice(&raw).map_err(|e| VerifiedImageStatus::Corrupt(format!("invalid image manifest: {e}")))
}

fn verify_manifest_signature(image_dir: &Path, raw_manifest: &[u8], allow_unsigned: bool) -> Result<(), String> {
    if allow_unsigned {
        return Ok(());
    }
    let sig_path = image_dir.join(IMAGE_MANIFEST_SIG_FILE);
    let sig = match crate::paths::read_regular_text_bounded(&sig_path, MAX_CACHED_MANIFEST_BYTES) {
        Ok(Some(s)) => s,
        Ok(None) => return Err(format!("unsigned sandbox image manifest (missing {})", sig_path.display())),
        Err(crate::paths::RegularReadError::Io(m) | crate::paths::RegularReadError::Malformed(m)) => return Err(m),
    };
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

/// Returns true when a base image manifest version meets [`MIN_BASE_IMAGE_VERSION`].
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

pub(crate) fn validate_manifest_filenames(manifest: &ImageManifest) -> Result<(), String> {
    for (label, actual, want) in [
        ("kernel", &manifest.kernel, KERNEL_IMAGE_FILE),
        ("initrd", &manifest.initrd, INITRD_IMAGE_FILE),
        ("rootfs", &manifest.rootfs, ROOTFS_IMAGE_FILE),
    ] {
        if !is_safe_guest_name(actual) || actual != want {
            return Err(format!("unexpected manifest {label} file name '{actual}' (expected '{want}')"));
        }
    }
    Ok(())
}

fn resolve_manifest_paths(
    image_dir: &Path,
    manifest: &ImageManifest,
) -> Result<(BaseImageLayout, ImageDigests), String> {
    if manifest.arch != "aarch64" {
        return Err(format!("unexpected image arch '{}'", manifest.arch));
    }
    validate_manifest_filenames(manifest)?;
    Ok((
        BaseImageLayout {
            version: manifest.version.clone(),
            kernel: image_dir.join(&manifest.kernel),
            initrd: image_dir.join(&manifest.initrd),
            rootfs: image_dir.join(&manifest.rootfs),
        },
        ImageDigests {
            kernel_sha256: manifest.kernel_sha256.clone(),
            initrd_sha256: manifest.initrd_sha256.clone(),
            rootfs_sha256: manifest.rootfs_sha256.clone(),
        },
    ))
}

fn validate_manifest_files_verified(
    image_dir: &Path,
    manifest: &ImageManifest,
) -> Result<VerifiedImageSnapshot, VerifiedImageStatus> {
    let (layout, digests) = resolve_manifest_paths(image_dir, manifest).map_err(VerifiedImageStatus::Corrupt)?;
    let k_stamp = verify_file_digest_and_stamp("kernel", &layout.kernel, &digests.kernel_sha256)?;
    let i_stamp = verify_file_digest_and_stamp("initrd", &layout.initrd, &digests.initrd_sha256)?;
    let r_stamp = verify_file_digest_and_stamp("rootfs", &layout.rootfs, &digests.rootfs_sha256)?;
    // Re-check earlier stamps after the longer rootfs hash so an external
    // writer replacing kernel/initrd mid-verification is never cached.
    let stamps = [k_stamp, i_stamp, r_stamp];
    for ((label, path), want) in
        [("kernel", &layout.kernel), ("initrd", &layout.initrd), ("rootfs", &layout.rootfs)].into_iter().zip(&stamps)
    {
        if file_stamp(path).as_ref() != Some(want) {
            return Err(VerifiedImageStatus::Corrupt(format!("{label} changed on disk during verification")));
        }
    }
    Ok(VerifiedImageSnapshot { layout, digests, stamps })
}

fn verify_file_digest_and_stamp(label: &str, path: &Path, expected: &str) -> Result<FileStamp, VerifiedImageStatus> {
    let mut file = match crate::paths::open_nonblocking_readonly(path) {
        Ok(Some(f)) => f,
        Ok(None) => return Err(VerifiedImageStatus::Missing(format!("{label} missing ({})", path.display()))),
        Err(e) => return Err(VerifiedImageStatus::Corrupt(format!("could not read {label}: {e}"))),
    };
    let Some(before) = file_stamp_of_file(&file) else {
        return Err(VerifiedImageStatus::Corrupt(format!("{label} ({}) is not a regular file", path.display())));
    };
    let actual = sha256_open_file(&mut file)
        .map_err(|e| VerifiedImageStatus::Corrupt(format!("could not read {label}: {e}")))?;
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(VerifiedImageStatus::Corrupt(format!(
            "{label} digest mismatch: expected {expected}, got {actual}"
        )));
    }
    if file_stamp_of_file(&file).as_ref() != Some(&before) || file_stamp(path).as_ref() != Some(&before) {
        return Err(VerifiedImageStatus::Corrupt(format!("{label} changed on disk during verification")));
    }
    Ok(before)
}

/// Compute lowercase hex SHA-256 of a file in streaming 64 KiB chunks.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    sha256_open_file(&mut file)
}

fn sha256_open_file(file: &mut File) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    while let n @ 1.. = file.read(&mut buf)? {
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

/// Compute a stable SHA-256 fingerprint of boot-time config fields.
pub fn boot_config_hash(config: &SandboxConfig) -> String {
    let mut hasher = Sha256::new();
    let mounts: Vec<(&Path, &str, Option<u64>, Option<u64>)> =
        config.mounts.iter().map(|m| (m.host_path.as_path(), m.guest_name.as_str(), m.host_dev, m.host_ino)).collect();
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

/// Check whether a verified base image version includes v0.3.0 guest host-key retirement.
pub fn base_image_supports_key_retirement(version: &str) -> bool {
    base_image_supports_balloon_telemetry(version)
}
/// Check whether a verified base image version includes v0.3.0 guest `/proc/meminfo` balloon telemetry.
pub fn base_image_supports_balloon_telemetry(version: &str) -> bool {
    parse_semver_prefix(version).is_some_and(|v| v >= (0, 3, 0))
}
/// Create a directory with mode `0700` on Unix.
pub fn create_private_dir(path: &Path) -> Result<(), SandboxError> {
    fs::create_dir_all(path).map_err(|e| SandboxError::Io(format!("create directory {}: {e}", path.display())))?;
    #[cfg(unix)]
    fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .map_err(|e| SandboxError::Io(format!("chmod {}: {e}", path.display())))?;
    Ok(())
}
fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// SHA-256 digests from the signed manifest for a verified base image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImageDigests {
    pub kernel_sha256: String,
    pub initrd_sha256: String,
    pub rootfs_sha256: String,
}

/// File metadata stamp captured from the exact file descriptors hashed during verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VerifiedImageSnapshot {
    pub layout: BaseImageLayout,
    pub digests: ImageDigests,
    stamps: [FileStamp; 3],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileStamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
    dev: u64,
    ino: u64,
}

impl VerifiedImageSnapshot {
    #[cfg(test)]
    pub(crate) fn unverified_for_test(layout: BaseImageLayout) -> Self {
        let zero = FileStamp { len: 0, modified: None, dev: 0, ino: 0 };
        let digests =
            ImageDigests { kernel_sha256: String::new(), initrd_sha256: String::new(), rootfs_sha256: String::new() };
        Self { layout, digests, stamps: [zero.clone(), zero.clone(), zero] }
    }

    pub(crate) fn rootfs_stamp(&self) -> &FileStamp {
        &self.stamps[2]
    }

    pub(crate) fn matches_disk(&self, expected: &BaseImageLayout, allow_unsigned: bool) -> bool {
        if &self.layout != expected {
            return false;
        }
        let current = [file_stamp(&expected.kernel), file_stamp(&expected.initrd), file_stamp(&expected.rootfs)];
        if !current.iter().zip(&self.stamps).all(|(cur, want)| cur.as_ref() == Some(want)) {
            return false;
        }
        let Some(dir) = expected.kernel.parent() else { return false };
        matches!(inspect_quick_with_digests(dir, allow_unsigned), Ok((q, d)) if q == *expected && d == self.digests)
    }
}

pub(crate) fn file_stamp(path: &Path) -> Option<FileStamp> {
    file_stamp_from_meta(&fs::metadata(path).ok()?)
}
fn file_stamp_of_file(file: &File) -> Option<FileStamp> {
    file_stamp_from_meta(&file.metadata().ok()?)
}
fn file_stamp_from_meta(meta: &fs::Metadata) -> Option<FileStamp> {
    if !meta.is_file() {
        return None;
    }
    #[cfg(unix)]
    let (dev, ino) = (std::os::unix::fs::MetadataExt::dev(meta), std::os::unix::fs::MetadataExt::ino(meta));
    #[cfg(not(unix))]
    let (dev, ino) = (0, 0);
    Some(FileStamp { len: meta.len(), modified: meta.modified().ok(), dev, ino })
}

#[cfg(test)]
#[path = "image_tests.rs"]
mod tests;
