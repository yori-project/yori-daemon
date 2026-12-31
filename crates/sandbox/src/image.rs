//! Base Linux ARM64 image verification (minisign + SHA-256), APFS CoW disk
//! cloning, and VirtioFS bootstrap seed staging.

use crate::config::{MountSpec, NetworkMode, SandboxConfig, SandboxPaths, atomic_write_private};
use crate::mounts::is_safe_guest_name;
use crate::provider::{HostIdentity, SandboxError};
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
/// Minimum base image version carrying user-local `yori` migration and vsock clock sync.
/// Newer `0.3.0-debian12` images built from `v0.3.0` also emit `/proc/meminfo`
/// stats and reconcile rotated host keys; `0.2.0-debian12` remains accepted
/// while `sandbox-image-v2` is the default download and degrades gracefully.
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

/// Guest bootstrap metadata written to `seed/sandbox-config.json` (read-only).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuestSeedConfig {
    pub name: String,
    pub host_name: String,
    pub network: NetworkMode,
    pub rosetta: bool,
    pub mounts: Vec<String>,
}

/// Lightweight base image check for routine `status()` queries: authenticates
/// `manifest.json` and checks file presence without hashing the 2 GiB rootfs.
pub fn inspect_base_image_quick(image_dir: &Path) -> ImageStatus {
    inspect_with_mode(image_dir, false)
}

/// Full base image verification run immediately before booting or cloning:
/// authenticates `manifest.json` with minisign (unless dev opt-in is set) AND
/// checks SHA-256 digests of `vmlinux`, `initrd.img`, and `rootfs.img`.
pub fn inspect_base_image(image_dir: &Path) -> ImageStatus {
    inspect_with_mode(image_dir, true)
}

fn inspect_with_mode(image_dir: &Path, hash_files: bool) -> ImageStatus {
    let manifest_path = image_dir.join(IMAGE_MANIFEST_FILE);
    let raw = match fs::read(&manifest_path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return ImageStatus::Missing(format!("base sandbox image not installed at {}", image_dir.display()));
        }
        Err(e) => return ImageStatus::Corrupt(format!("could not read {}: {e}", manifest_path.display())),
    };
    if let Err(why) = verify_manifest_signature(image_dir, &raw) {
        return ImageStatus::Corrupt(why);
    }
    let manifest: ImageManifest = match serde_json::from_slice(&raw) {
        Ok(m) => m,
        Err(e) => return ImageStatus::Corrupt(format!("invalid image manifest: {e}")),
    };
    validate_manifest_files(image_dir, &manifest, hash_files)
}

fn verify_manifest_signature(image_dir: &Path, raw_manifest: &[u8]) -> Result<(), String> {
    if allow_unsigned_dev_images() {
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
pub(crate) fn check_existing_disk_size(disk_path: &Path, disk_gib: u64) -> Result<(), SandboxError> {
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

/// Stage the read-only VirtioFS `seed/` folder inside `seed_dir` containing
/// ONLY the host's public key (never `device.key`), guest bootstrap config,
/// and optional `yori-linux-aarch64` binary.
pub fn stage_seed_dir_in(seed: &Path, config: &SandboxConfig, host: &HostIdentity) -> Result<(), SandboxError> {
    create_private_dir(seed)?;
    let key_trimmed = host.public_key.trim();
    if key_trimmed.is_empty() {
        return Err(SandboxError::Config("host public key is required to pair sandbox".into()));
    }
    record_retired_seed_host_key(seed, key_trimmed)?;
    atomic_write_private(&seed.join("host.pub"), format!("{key_trimmed}\n").as_bytes())?;

    let guest_cfg = GuestSeedConfig {
        name: config.name.clone(),
        host_name: host.host_name.clone(),
        network: config.network,
        rosetta: config.rosetta,
        mounts: config.mounts.iter().map(|m: &MountSpec| m.guest_name.clone()).collect(),
    };
    let encoded = serde_json::to_vec_pretty(&guest_cfg)
        .map_err(|e| SandboxError::Io(format!("encode guest seed config: {e}")))?;
    atomic_write_private(&seed.join("sandbox-config.json"), &encoded)?;

    sync_staged_daemon(seed, host.linux_daemon_bin.as_deref())
}

fn record_retired_seed_host_key(seed: &Path, new_key: &str) -> Result<(), SandboxError> {
    let prev = read_optional_seed_file(&seed.join("host.pub"))?.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let retired_path = seed.join("retired-hosts.pub");
    let mut retired: Vec<String> = read_optional_seed_file(&retired_path)?
        .map(|s| s.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
        .unwrap_or_default();
    if let Some(old) = prev
        && old != new_key
        && !retired.iter().any(|k| k == &old)
    {
        retired.push(old);
    }
    retired.retain(|k| k != new_key);
    if !retired.is_empty() {
        atomic_write_private(&retired_path, format!("{}\n", retired.join("\n")).as_bytes())?;
    }
    Ok(())
}

fn read_optional_seed_file(path: &Path) -> Result<Option<String>, SandboxError> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(SandboxError::Io(format!("read {}: {e}", path.display()))),
    }
}

/// Check whether a verified base image version includes v0.3.0 guest host-key retirement.
pub fn base_image_supports_key_retirement(version: &str) -> bool {
    parse_semver_prefix(version).is_some_and(|v| v >= (0, 3, 0))
}

/// Check whether launching with `host_pubkey` against `version` would require
/// v0.3.0+ guest host-key retirement without mutating `seed/`.
pub fn check_image_supports_host_key(seed: &Path, host_pubkey: &str, version: &str) -> Result<(), SandboxError> {
    if base_image_supports_key_retirement(version) {
        return Ok(());
    }
    verify_image_supports_seed_keys(seed, version)?;
    let rotated = read_optional_seed_file(&seed.join("host.pub"))?
        .is_some_and(|s| !s.trim().is_empty() && s.trim() != host_pubkey.trim());
    if rotated { Err(rotated_key_image_error(version)) } else { Ok(()) }
}

pub(crate) fn verify_image_supports_seed_keys(seed: &Path, version: &str) -> Result<(), SandboxError> {
    let has_retired = read_optional_seed_file(&seed.join("retired-hosts.pub"))?
        .is_some_and(|s| s.lines().any(|l| !l.trim().is_empty()));
    if has_retired && !base_image_supports_key_retirement(version) {
        Err(rotated_key_image_error(version))
    } else {
        Ok(())
    }
}

fn rotated_key_image_error(version: &str) -> SandboxError {
    SandboxError::Config(format!(
        "host device key was rotated, which requires sandbox base image 0.3.0+ to retire the old key (installed: {version}); run Repair image or Reset disk"
    ))
}

/// Stage `seed/` at the default instance path.
pub fn stage_seed_dir(paths: &SandboxPaths, config: &SandboxConfig, host: &HostIdentity) -> Result<(), SandboxError> {
    stage_seed_dir_in(&paths.seed_dir(), config, host)
}

fn sync_staged_daemon(seed: &Path, daemon_bin: Option<&Path>) -> Result<(), SandboxError> {
    let staged_daemon = seed.join("yori-linux-aarch64");
    if let Some(src) = daemon_bin.filter(|p| p.is_file()) {
        let tmp = seed.join("yori-linux-aarch64.tmp");
        fs::copy(src, &tmp).map_err(|e| SandboxError::Io(format!("stage linux daemon binary: {e}")))?;
        #[cfg(unix)]
        let _ = fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o755));
        fs::rename(&tmp, &staged_daemon).map_err(|e| SandboxError::Io(format!("publish linux daemon binary: {e}")))?;
    } else if staged_daemon.exists() {
        let _ = fs::remove_file(&staged_daemon);
    }
    Ok(())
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

#[cfg(test)]
#[path = "image_tests.rs"]
mod tests;
