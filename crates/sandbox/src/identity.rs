//! Host-verified sandbox identity persistence and Yori device-key parsing
//! delegated directly to `yori_net::PublicKey` (D22).

use crate::config::atomic_write_private;
use crate::provider::SandboxError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read as _;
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

/// Load a persisted identity file non-blockingly, requiring a bounded regular
/// file and reporting any invalid or non-regular entry as corrupt.
pub fn load_persisted_identity_at(path: &Path) -> IdentityLoad {
    let text = match read_regular_identity_file(path) {
        Ok(Some(t)) => t,
        Ok(None) => return IdentityLoad::Missing,
        Err(msg) => return IdentityLoad::Corrupt(msg),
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

fn read_regular_identity_file(path: &Path) -> Result<Option<String>, String> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.custom_flags(libc::O_NONBLOCK);
    }
    let file = match opts.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("could not read {}: {e}", path.display())),
    };
    let meta = file.metadata().map_err(|e| format!("could not inspect {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    let mut buf = Vec::new();
    file.take(MAX_IDENTITY_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("could not read {}: {e}", path.display()))?;
    if buf.len() as u64 > MAX_IDENTITY_BYTES {
        return Err(format!("{} exceeds {MAX_IDENTITY_BYTES} bytes", path.display()));
    }
    String::from_utf8(buf).map(Some).map_err(|e| format!("{} is not valid UTF-8: {e}", path.display()))
}

/// Derive Yori's 16-hex-character fingerprint from a device public key.
pub fn derive_key_fingerprint(public_key: &str) -> Result<String, SandboxError> {
    Ok(parse_public_key(public_key)?.fingerprint().hex())
}

#[cfg(test)]
mod tests {
    use super::*;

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
