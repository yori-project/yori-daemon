//! Read-only VirtioFS `seed/` staging and host-key retirement compatibility checks.

use crate::config::{MountSpec, NetworkMode, SandboxConfig, SandboxPaths, atomic_write_private};
use crate::image::{base_image_supports_key_retirement, create_private_dir};
use crate::provider::{HostIdentity, SandboxError};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// Guest bootstrap metadata written to `seed/sandbox-config.json` (read-only).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuestSeedConfig {
    pub name: String,
    pub host_name: String,
    pub network: NetworkMode,
    pub rosetta: bool,
    pub mounts: Vec<String>,
}

const ALLOWED_SEED_FILES: &[&str] = &["host.pub", "retired-hosts.pub", "sandbox-config.json", "yori-linux-aarch64"];

/// Stage the read-only VirtioFS `seed/` folder inside `seed_dir` containing
/// ONLY the host's public key (never `device.key`), guest bootstrap config,
/// and optional `yori-linux-aarch64` binary.
pub fn stage_seed_dir_in(seed: &Path, config: &SandboxConfig, host: &HostIdentity) -> Result<(), SandboxError> {
    ensure_safe_seed_dir(seed)?;
    let key_trimmed = host.public_key.trim();
    if key_trimmed.is_empty() {
        return Err(SandboxError::Config("host public key is required to pair sandbox".into()));
    }
    let canonical_key = normalize_seed_key(key_trimmed);
    record_retired_seed_host_key(seed, &canonical_key)?;
    atomic_write_private(&seed.join("host.pub"), format!("{canonical_key}\n").as_bytes())?;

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

/// Non-mutating validation of an existing `seed/` directory (used by preflights
/// before stopping a running VM on restart).
pub(crate) fn validate_seed_dir_readonly(seed: &Path) -> Result<(), SandboxError> {
    match fs::symlink_metadata(seed) {
        Ok(meta) if meta.file_type().is_dir() => verify_seed_entries(seed, false),
        Ok(_) => Err(SandboxError::Config(format!(
            "refusing to share symlinked or non-directory sandbox seed folder {}",
            seed.display()
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(SandboxError::Io(format!("inspect {}: {e}", seed.display()))),
    }
}

fn ensure_safe_seed_dir(seed: &Path) -> Result<(), SandboxError> {
    match fs::symlink_metadata(seed) {
        Ok(meta) if meta.file_type().is_dir() => {
            verify_seed_entries(seed, true)?;
            #[cfg(unix)]
            fs::set_permissions(seed, std::os::unix::fs::PermissionsExt::from_mode(0o700))
                .map_err(|e| SandboxError::Io(format!("chmod {}: {e}", seed.display())))?;
            Ok(())
        }
        Ok(_) => Err(SandboxError::Config(format!(
            "refusing to share symlinked or non-directory sandbox seed folder {}",
            seed.display()
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => create_verified_seed_dir(seed),
        Err(e) => Err(SandboxError::Io(format!("inspect {}: {e}", seed.display()))),
    }
}

fn create_verified_seed_dir(seed: &Path) -> Result<(), SandboxError> {
    create_private_dir(seed)?;
    let meta =
        fs::symlink_metadata(seed).map_err(|err| SandboxError::Io(format!("inspect {}: {err}", seed.display())))?;
    if !meta.file_type().is_dir() {
        return Err(SandboxError::Config(format!("sandbox seed path {} is not a real directory", seed.display())));
    }
    Ok(())
}

fn verify_seed_entries(seed: &Path, cleanup_temps: bool) -> Result<(), SandboxError> {
    let entries = fs::read_dir(seed).map_err(|e| SandboxError::Io(format!("read {}: {e}", seed.display())))?;
    for entry in entries {
        let entry = entry.map_err(|e| SandboxError::Io(format!("read entry in {}: {e}", seed.display())))?;
        verify_one_seed_entry(seed, &entry, cleanup_temps)?;
    }
    Ok(())
}

fn verify_one_seed_entry(seed: &Path, entry: &fs::DirEntry, cleanup_temps: bool) -> Result<(), SandboxError> {
    let ft = entry.file_type().map_err(|e| SandboxError::Io(format!("stat {}: {e}", entry.path().display())))?;
    let fname = entry.file_name();
    let name = fname.to_str();
    if ft.is_file() && name.is_some_and(is_recognized_seed_temp) {
        if cleanup_temps {
            fs::remove_file(entry.path())
                .map_err(|e| SandboxError::Io(format!("clean temp seed file {}: {e}", entry.path().display())))?;
        }
        return Ok(());
    }
    let allowed = name.is_some_and(|n| ALLOWED_SEED_FILES.contains(&n));
    if !ft.is_file() || !allowed {
        return Err(SandboxError::Config(format!(
            "unexpected or unsafe entry '{}' in sandbox seed folder {}; inspect or run Reset disk",
            fname.to_string_lossy(),
            seed.display()
        )));
    }
    Ok(())
}

fn is_recognized_seed_temp(name: &str) -> bool {
    if name == "yori-linux-aarch64.tmp" {
        return true;
    }
    for prefix in ["host.tmp.", "retired-hosts.tmp.", "sandbox-config.tmp."] {
        if let Some(rest) = name.strip_prefix(prefix)
            && let Some((pid, seq)) = rest.split_once('.')
            && !pid.is_empty()
            && !seq.is_empty()
            && pid.bytes().all(|b| b.is_ascii_digit())
            && seq.bytes().all(|b| b.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

/// Stage `seed/` at the default instance path.
pub fn stage_seed_dir(paths: &SandboxPaths, config: &SandboxConfig, host: &HostIdentity) -> Result<(), SandboxError> {
    stage_seed_dir_in(&paths.seed_dir(), config, host)
}

/// Check whether launching with `host_pubkey` against `version` would require
/// v0.3.0+ guest host-key retirement without mutating `seed/`, and require a
/// known previous `seed/host.pub` on any already-paired disk so host-key
/// rotation cannot silently skip retiring the old key.
pub fn check_image_supports_host_key(
    instance_dir: &Path,
    host_pubkey: &str,
    version: &str,
) -> Result<(), SandboxError> {
    let seed = SandboxPaths::seed_dir_in(instance_dir);
    let prev_host = read_validated_seed_host_key(&seed)?;
    let paired = path_exists_or_inaccessible(&instance_dir.join("identity.json"))
        || path_exists_or_inaccessible(&instance_dir.join("state.json"));
    if paired && prev_host.is_none() {
        return Err(SandboxError::RecoveryRequired(
            "existing paired sandbox disk is missing seed/host.pub; cannot verify whether the host device key rotated — run Reset disk to recreate safely".into(),
        ));
    }
    verify_image_supports_seed_keys(&seed, version)?;
    let next_retired = next_retired_seed_keys(&seed, host_pubkey)?;
    let _ = encode_retired_seed_keys(&next_retired)?;
    if base_image_supports_key_retirement(version) {
        return Ok(());
    }
    let want = normalize_seed_key(host_pubkey);
    if prev_host.as_deref().is_some_and(|p| p != want) { Err(rotated_key_image_error(version)) } else { Ok(()) }
}

fn read_validated_seed_host_key(seed: &Path) -> Result<Option<String>, SandboxError> {
    let Some(raw) =
        read_optional_seed_file(&seed.join("host.pub"))?.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    crate::identity::parse_public_key(&raw).map(|pk| Some(pk.to_string())).map_err(|_| {
        SandboxError::RecoveryRequired(
            "existing sandbox seed/host.pub contains an invalid host public key; run Reset disk to recover safely"
                .into(),
        )
    })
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

fn normalize_seed_key(raw: &str) -> String {
    let trimmed = raw.trim();
    crate::identity::parse_public_key(trimmed).map(|pk| pk.to_string()).unwrap_or_else(|_| trimmed.to_string())
}

fn next_retired_seed_keys(seed: &Path, new_key: &str) -> Result<Vec<String>, SandboxError> {
    let canonical_new = normalize_seed_key(new_key);
    let prev =
        read_optional_seed_file(&seed.join("host.pub"))?.map(|s| normalize_seed_key(&s)).filter(|s| !s.is_empty());
    let mut retired = load_retired_seed_keys(&seed.join("retired-hosts.pub"))?;
    if let Some(old) = prev
        && old != canonical_new
        && !retired.iter().any(|k| k == &old)
    {
        retired.push(old);
    }
    retired.retain(|k| k != &canonical_new);
    Ok(retired)
}

fn encode_retired_seed_keys(retired: &[String]) -> Result<Option<String>, SandboxError> {
    if retired.is_empty() {
        return Ok(None);
    }
    let body = format!("{}\n", retired.join("\n"));
    if body.len() as u64 > MAX_SEED_KEY_FILE_BYTES {
        return Err(SandboxError::RecoveryRequired(format!(
            "retired host-key list exceeds {MAX_SEED_KEY_FILE_BYTES} bytes; run Reset disk to clear old host keys"
        )));
    }
    Ok(Some(body))
}

fn record_retired_seed_host_key(seed: &Path, new_key: &str) -> Result<(), SandboxError> {
    let retired = next_retired_seed_keys(seed, new_key)?;
    write_retired_seed_keys(&seed.join("retired-hosts.pub"), &retired)
}

const MAX_SEED_KEY_FILE_BYTES: u64 = 64 * 1024;

fn load_retired_seed_keys(retired_path: &Path) -> Result<Vec<String>, SandboxError> {
    let mut retired = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if let Some(existing) = read_optional_seed_file(retired_path)? {
        for line in existing.lines().map(normalize_seed_key).filter(|l| !l.is_empty()) {
            if seen.insert(line.clone()) {
                retired.push(line);
            }
        }
    }
    Ok(retired)
}

fn write_retired_seed_keys(retired_path: &Path, retired: &[String]) -> Result<(), SandboxError> {
    if let Some(body) = encode_retired_seed_keys(retired)? {
        atomic_write_private(retired_path, body.as_bytes())?;
    } else if retired_path.exists() {
        let _ = fs::remove_file(retired_path);
    }
    Ok(())
}

fn read_optional_seed_file(path: &Path) -> Result<Option<String>, SandboxError> {
    match crate::paths::read_regular_text_bounded(path, MAX_SEED_KEY_FILE_BYTES) {
        Ok(text) => Ok(text),
        Err(crate::paths::RegularReadError::Io(e) | crate::paths::RegularReadError::Malformed(e)) => {
            Err(SandboxError::RecoveryRequired(format!(
                "invalid sandbox seed host-key metadata {}: {e}; run Reset disk or Repair image",
                path.display()
            )))
        }
    }
}

fn path_exists_or_inaccessible(path: &Path) -> bool {
    !matches!(fs::metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

fn rotated_key_image_error(version: &str) -> SandboxError {
    SandboxError::Config(format!(
        "host device key was rotated, which requires sandbox base image 0.3.0+ to retire the old key (installed: {version}); run Repair image or Reset disk"
    ))
}

pub(crate) fn sync_staged_daemon(seed: &Path, daemon_bin: Option<&Path>) -> Result<(), SandboxError> {
    let staged_daemon = seed.join("yori-linux-aarch64");
    if let Some(src) = daemon_bin.filter(|p| p.is_file()) {
        let tmp = seed.join("yori-linux-aarch64.tmp");
        if let Err(e) = fs::copy(src, &tmp) {
            let _ = fs::remove_file(&tmp);
            return Err(SandboxError::Io(format!("stage linux daemon binary: {e}")));
        }
        #[cfg(unix)]
        let _ = fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o755));
        fs::rename(&tmp, &staged_daemon).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            SandboxError::Io(format!("publish linux daemon binary: {e}"))
        })?;
    } else {
        match fs::remove_file(&staged_daemon) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(SandboxError::Io(format!(
                    "remove stale staged guest daemon {}: {e}",
                    staged_daemon.display()
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_seed_key_metadata_fails_closed_as_recovery_required() {
        let root = std::env::temp_dir().join(format!("yori-sb-seed-limit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let seed_dir = root.join("seed");
        fs::create_dir_all(&seed_dir).unwrap();
        let big = seed_dir.join("retired-hosts.pub");
        fs::write(&big, vec![b'a'; (MAX_SEED_KEY_FILE_BYTES as usize) + 64]).unwrap();
        let err = verify_image_supports_seed_keys(&seed_dir, "0.2.6").unwrap_err();
        assert!(matches!(err, SandboxError::RecoveryRequired(_)), "unexpected error: {err:?}");
        // Preflight must also validate retired-hosts.pub on v0.3.0+ images before stopping a running VM.
        let err_v3 = check_image_supports_host_key(&root, "some-key", "0.3.0").unwrap_err();
        assert!(matches!(err_v3, SandboxError::RecoveryRequired(_)), "unexpected v0.3.0 error: {err_v3:?}");
        let host_pub = seed_dir.join("host.pub");
        fs::write(&host_pub, vec![b'b'; (MAX_SEED_KEY_FILE_BYTES as usize) + 64]).unwrap();
        let err2 = read_optional_seed_file(&host_pub).unwrap_err();
        assert!(matches!(err2, SandboxError::RecoveryRequired(_)), "unexpected error: {err2:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn key_rotation_overflowing_retired_list_fails_in_preflight_without_clobbering() {
        let root = std::env::temp_dir().join(format!("yori-sb-seed-rot-cap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let seed_dir = root.join("seed");
        fs::create_dir_all(&seed_dir).unwrap();
        let old_key = yori_net::DeviceKey::generate().unwrap().public().to_string();
        let new_key = yori_net::DeviceKey::generate().unwrap().public().to_string();
        // Fill retired-hosts.pub to just under 64 KiB so rotating in `old_key` overflows the cap.
        let mut lines: Vec<String> = (0..1023).map(|i| format!("key-{i:04}-{}", "x".repeat(54))).collect();
        let pad_len = (MAX_SEED_KEY_FILE_BYTES as usize) - lines.len() * 64 - 16;
        lines.push(format!("pad-{}", "z".repeat(pad_len - 5)));
        let existing = format!("{}\n", lines.join("\n"));
        assert!(existing.len() as u64 <= MAX_SEED_KEY_FILE_BYTES);
        assert!((existing.len() + old_key.len() + 1) as u64 > MAX_SEED_KEY_FILE_BYTES);
        let retired_path = seed_dir.join("retired-hosts.pub");
        fs::write(&retired_path, &existing).unwrap();
        fs::write(seed_dir.join("host.pub"), format!("{old_key}\n")).unwrap();

        let err = check_image_supports_host_key(&root, &new_key, "0.3.0").unwrap_err();
        assert!(
            matches!(err, SandboxError::RecoveryRequired(ref msg) if msg.contains("retired host-key list exceeds")),
            "preflight must fail closed on size cap: {err:?}"
        );
        let err2 = record_retired_seed_host_key(&seed_dir, &new_key).unwrap_err();
        assert!(
            matches!(err2, SandboxError::RecoveryRequired(ref msg) if msg.contains("retired host-key list exceeds")),
            "write must fail closed on size cap: {err2:?}"
        );
        assert_eq!(fs::read_to_string(&retired_path).unwrap(), existing, "existing retired-hosts.pub must stay intact");
        let _ = fs::remove_dir_all(&root);
    }
}
