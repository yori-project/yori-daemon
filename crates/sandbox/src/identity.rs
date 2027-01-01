//! Host-verified sandbox identity persistence and Yori device-key parsing
//! delegated directly to `yori_net::PublicKey` (D22).

use crate::config::atomic_write_private;
use crate::paths::{RegularReadError, read_regular_text_bounded};
use crate::provider::SandboxError;
use serde::{Deserialize, Serialize};
use std::path::Path;
use yori_net::PublicKey;

const MAX_IDENTITY_BYTES: u64 = 16 * 1024;

/// Host-verified sandbox identity persisted in `identity.json` (or legacy
/// `state.json`) under the active instance generation directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedSandboxIdentity {
    /// Monotonic generation that enrolled this key (0 for imported legacy v0.2.x state).
    #[serde(default)]
    pub generation: u64,
    pub fingerprint: String,
    pub public_key: String,
}

/// Result of loading an instance's persisted identity — distinguishes absent
/// from corrupt so existing generations never silently re-enroll.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentityLoad {
    Missing,
    Valid(PersistedSandboxIdentity),
    Corrupt(String),
}

/// Persist the host-verified sandbox identity atomically (`0600` + dir fsync).
pub fn save_persisted_identity_at(path: &Path, identity: &PersistedSandboxIdentity) -> Result<(), SandboxError> {
    let bytes =
        serde_json::to_vec_pretty(identity).map_err(|e| SandboxError::Io(format!("encode identity.json: {e}")))?;
    atomic_write_private(path, &bytes)
}

/// Load a legacy directory's persisted identity from `identity.json` / `state.json`,
/// reporting corruption if both files hold valid keys that disagree.
pub fn load_legacy_dir_identity(dir: &Path) -> IdentityLoad {
    match (load_persisted_identity_at(&dir.join("identity.json")), load_persisted_identity_at(&dir.join("state.json")))
    {
        (IdentityLoad::Valid(a), IdentityLoad::Valid(b)) if a.public_key != b.public_key => {
            IdentityLoad::Corrupt("legacy identity.json disagrees with legacy state.json".into())
        }
        (IdentityLoad::Missing, legacy) => legacy,
        (other, _) => other,
    }
}

/// Load a legacy directory's persisted identity for reset planning/recovery:
/// rejects conflicting valid keys while preserving a sole valid key if the
/// sibling file is missing or corrupt.
pub fn load_legacy_dir_identity_for_reset(dir: &Path) -> IdentityLoad {
    match (load_persisted_identity_at(&dir.join("identity.json")), load_persisted_identity_at(&dir.join("state.json")))
    {
        (IdentityLoad::Valid(a), IdentityLoad::Valid(b)) if a.public_key != b.public_key => {
            IdentityLoad::Corrupt("legacy identity.json disagrees with legacy state.json".into())
        }
        (IdentityLoad::Valid(id), _) | (_, IdentityLoad::Valid(id)) => IdentityLoad::Valid(id),
        (IdentityLoad::Missing, other) => other,
        (other, _) => other,
    }
}

/// Load a persisted identity file non-blockingly, requiring a bounded regular
/// file and reporting any invalid or non-regular entry as corrupt.
pub fn load_persisted_identity_at(path: &Path) -> IdentityLoad {
    let text = match read_regular_text_bounded(path, MAX_IDENTITY_BYTES) {
        Ok(Some(t)) => t,
        Ok(None) => return IdentityLoad::Missing,
        Err(RegularReadError::Io(msg) | RegularReadError::Malformed(msg)) => return IdentityLoad::Corrupt(msg),
    };
    let id: PersistedSandboxIdentity = match serde_json::from_str(&text) {
        Ok(id) => id,
        Err(e) => return IdentityLoad::Corrupt(format!("invalid identity JSON in {}: {e}", path.display())),
    };
    let Ok(parsed) = parse_public_key(&id.public_key) else {
        return IdentityLoad::Corrupt(format!("invalid public key in {}", path.display()));
    };
    let expected_fp = parsed.fingerprint().hex();
    if id.fingerprint.to_ascii_lowercase() != expected_fp {
        return IdentityLoad::Corrupt(format!(
            "fingerprint mismatch in {} (stored {}, derived {expected_fp})",
            path.display(),
            id.fingerprint
        ));
    }
    IdentityLoad::Valid(PersistedSandboxIdentity {
        generation: id.generation,
        fingerprint: expected_fp,
        public_key: parsed.to_string(),
    })
}

/// Parse a Yori Ed25519 device public key using `yori_net::PublicKey`.
pub fn parse_public_key(public_key: &str) -> Result<PublicKey, SandboxError> {
    PublicKey::parse(public_key.trim()).map_err(|e| SandboxError::Config(format!("invalid sandbox public key: {e}")))
}

/// Derive Yori's 16-hex-character fingerprint from a device public key.
pub fn derive_key_fingerprint(public_key: &str) -> Result<String, SandboxError> {
    Ok(parse_public_key(public_key)?.fingerprint().hex())
}

pub(crate) const MISSING_DISK_MSG: &str =
    "sandbox disk for existing generation is missing; run Reset disk to recreate safely";

pub(crate) fn is_regular_disk_file(dir: &Path) -> bool {
    std::fs::symlink_metadata(crate::config::SandboxPaths::disk_image_in(dir)).is_ok_and(|m| m.file_type().is_file())
}

pub(crate) fn requires_existing_disk(
    state: &crate::instance::ActiveState,
    paths: &crate::config::SandboxPaths,
) -> bool {
    state.enrolled_public_key.is_some()
        || state.legacy_dir.is_some()
        || matches!(state.load_identity(paths), IdentityLoad::Valid(_))
}

/// Surface `RecoveryRequired` for a missing enrolled disk or `IdentityMismatch`
/// for a populated disk missing `identity.json`.
pub(crate) fn check_disk_identity_status(
    state: &crate::instance::ActiveState,
    paths: &crate::config::SandboxPaths,
    disk_exists: bool,
) -> Option<crate::provider::SandboxStatus> {
    if !disk_exists && requires_existing_disk(state, paths) {
        return Some(crate::provider::SandboxStatus::with_phase(
            crate::provider::SandboxPhase::RecoveryRequired,
            MISSING_DISK_MSG,
        ));
    }
    if disk_exists
        && !crate::instance::is_fresh_first_boot(state)
        && matches!(state.load_identity(paths), IdentityLoad::Missing)
    {
        return Some(crate::provider::SandboxStatus::with_phase(
            crate::provider::SandboxPhase::IdentityMismatch,
            "sandbox disk exists without a verified identity.json; use Reset disk to recreate safely",
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn sample_key() -> String {
        yori_net::DeviceKey::generate().unwrap().public().to_string()
    }

    #[test]
    fn derives_stable_16_hex_fingerprint_and_rejects_bad_keys() {
        let key = sample_key();
        let fp = derive_key_fingerprint(&key).unwrap();
        assert_eq!(fp.len(), 16);
        assert_eq!(fp, derive_key_fingerprint(&key.to_uppercase()).unwrap());
        assert!(derive_key_fingerprint("not-a-valid-key").is_err());
        assert!(derive_key_fingerprint(&"a".repeat(52)).is_err(), "all-zero bytes are not a valid Ed25519 key");
    }

    #[cfg(unix)]
    #[test]
    fn load_identity_rejects_fifo_nonblockingly_and_oversized_files() {
        let root = std::env::temp_dir().join(format!("yori-sb-id-fifo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let fifo = root.join("identity.json");
        let c_path = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        assert!(matches!(load_persisted_identity_at(&fifo), IdentityLoad::Corrupt(m) if m.contains("regular file")));

        let big = root.join("big.json");
        fs::write(&big, vec![b' '; (MAX_IDENTITY_BYTES as usize) + 64]).unwrap();
        assert!(matches!(load_persisted_identity_at(&big), IdentityLoad::Corrupt(m) if m.contains("exceeds")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn distinguishes_missing_valid_and_corrupt_identity_files() {
        let dir = std::env::temp_dir().join(format!("yori-sb-id-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("identity.json");
        assert_eq!(load_persisted_identity_at(&path), IdentityLoad::Missing);

        let key = sample_key();
        let fp = derive_key_fingerprint(&key).unwrap();
        let id = PersistedSandboxIdentity { generation: 3, fingerprint: fp, public_key: key };
        save_persisted_identity_at(&path, &id).unwrap();
        assert_eq!(load_persisted_identity_at(&path), IdentityLoad::Valid(id));

        fs::write(&path, b"{not json").unwrap();
        assert!(matches!(load_persisted_identity_at(&path), IdentityLoad::Corrupt(_)));
        let _ = fs::remove_dir_all(&dir);
    }
}
