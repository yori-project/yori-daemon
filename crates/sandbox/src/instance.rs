//! Durable sandbox instance generations, lifecycle intents, operation outcomes,
//! and backward-compatible v0.2.x legacy migration/adoption (Phase 1).

use crate::config::{SandboxConfig, SandboxPaths, atomic_write_private};
use crate::identity::{IdentityLoad, PersistedSandboxIdentity, load_persisted_identity_at, save_persisted_identity_at};
use crate::provider::SandboxError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Current schema version of `active.json`.
pub const ACTIVE_STATE_SCHEMA: u32 = 1;

/// Boot/disk format of a sandbox instance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstanceFormat {
    #[default]
    LegacyDirectBoot,
    UefiCloud,
}

/// Long-running sandbox lifecycle action recorded for durable recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationKind {
    Start,
    Stop,
    Restart,
    ResetDisk,
    RepairImage,
}

/// Durable intent persisted before mutating disks, supervisors, or pairing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LifecycleIntent {
    Starting {
        generation: u64,
        /// True only when this start is creating a brand-new disk with no
        /// prior identity; allows first-boot recovery without weakening
        /// identity enforcement on existing disks.
        #[serde(default)]
        fresh_generation: bool,
    },
    Resetting {
        generation: u64,
        public_key: Option<String>,
    },
}

/// Last completed durable operation outcome, recovered by reconnecting clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationOutcome {
    pub id: u64,
    pub action: OperationKind,
    pub ok: bool,
    pub error: Option<String>,
}

/// Durable instance root record persisted at `instances/default/active.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveState {
    pub schema: u32,
    pub format: InstanceFormat,
    /// Strictly monotonic counter; incremented on every new disk creation and
    /// never reset even after `ResetDisk`.
    pub next_generation: u64,
    pub active_generation: Option<u64>,
    /// Set when adopting a live v0.2.x legacy supervisor in place so we never
    /// move an open `disk.img` or `vm.sock`.
    #[serde(default)]
    pub legacy_dir: Option<PathBuf>,
    #[serde(default)]
    pub intent: Option<LifecycleIntent>,
    /// Next operation ID to allocate (persisted before acknowledging `Accepted`).
    #[serde(default)]
    pub next_operation_id: u64,
    /// In-flight lifecycle operation recorded before returning `Accepted`.
    #[serde(default)]
    pub active_operation: Option<(u64, OperationKind)>,
    /// Enrolled sandbox public key persisted independently of `identity.json`
    /// so `ResetDisk` can still retire `trust.json` when `identity.json` is damaged.
    #[serde(default)]
    pub enrolled_public_key: Option<String>,
    #[serde(default)]
    pub last_operation: Option<OperationOutcome>,
}

impl Default for ActiveState {
    fn default() -> Self {
        Self {
            schema: ACTIVE_STATE_SCHEMA,
            format: InstanceFormat::LegacyDirectBoot,
            next_generation: 1,
            active_generation: None,
            legacy_dir: None,
            intent: None,
            next_operation_id: 1,
            active_operation: None,
            enrolled_public_key: None,
            last_operation: None,
        }
    }
}

impl ActiveState {
    /// Load `active.json` if present, returning `Ok(None)` when genuinely absent.
    pub fn load(path: &Path) -> Result<Option<Self>, SandboxError> {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(SandboxError::Io(format!("read {}: {e}", path.display()))),
        };
        let state: Self = serde_json::from_str(&text)
            .map_err(|e| SandboxError::Config(format!("invalid {}: {e}", path.display())))?;
        if state.schema != ACTIVE_STATE_SCHEMA {
            return Err(SandboxError::Config(format!(
                "unsupported sandbox active.json schema {} (expected {ACTIVE_STATE_SCHEMA})",
                state.schema
            )));
        }
        Ok(Some(state))
    }

    /// Persist `active.json` atomically (`0600` + parent-dir fsync).
    pub fn save(&self, path: &Path) -> Result<(), SandboxError> {
        let bytes =
            serde_json::to_vec_pretty(self).map_err(|e| SandboxError::Io(format!("encode active.json: {e}")))?;
        atomic_write_private(path, &bytes)
    }

    /// Allocate the next monotonic generation without resetting the counter.
    pub fn allocate_generation(&mut self) -> u64 {
        let generation = self.next_generation.max(1);
        self.next_generation = generation + 1;
        self.active_generation = Some(generation);
        self.legacy_dir = None;
        generation
    }

    /// Directory holding the active generation's disk, socket, and identity.
    pub fn active_dir(&self, paths: &SandboxPaths) -> Option<PathBuf> {
        if let Some(dir) = &self.legacy_dir {
            return Some(dir.clone());
        }
        self.active_generation.map(|g| paths.generation_dir(g))
    }

    /// Load the active generation's identity file (`identity.json`, falling back
    /// to legacy `state.json` inside an adopted legacy directory), validating
    /// owning generation and enrolled key consistency.
    pub fn load_identity(&self, paths: &SandboxPaths) -> IdentityLoad {
        let Some(dir) = self.active_dir(paths) else {
            return IdentityLoad::Missing;
        };
        let primary = dir.join("identity.json");
        let loaded = match load_persisted_identity_at(&primary) {
            IdentityLoad::Missing if self.legacy_dir.is_some() => load_persisted_identity_at(&dir.join("state.json")),
            other => other,
        };
        let IdentityLoad::Valid(id) = loaded else { return loaded };
        if self.legacy_dir.is_none()
            && let Some(expected_gen) = self.active_generation
            && id.generation != expected_gen
        {
            return IdentityLoad::Corrupt(format!(
                "sandbox identity generation {} does not match active generation {expected_gen}",
                id.generation
            ));
        }
        if let Some(enrolled) = &self.enrolled_public_key
            && enrolled != &id.public_key
        {
            return IdentityLoad::Corrupt("sandbox identity key disagrees with enrolled active state".into());
        }
        IdentityLoad::Valid(id)
    }

    /// Save the verified identity for the active generation.
    pub fn save_identity(&self, paths: &SandboxPaths, id: &PersistedSandboxIdentity) -> Result<(), SandboxError> {
        let Some(dir) = self.active_dir(paths) else {
            return Err(SandboxError::Config("cannot persist sandbox identity without an active generation".into()));
        };
        let target = if self.legacy_dir.is_some() { dir.join("state.json") } else { dir.join("identity.json") };
        save_persisted_identity_at(&target, id)
    }
}

/// Scan `instance_root` for any existing `gen-<N>` directories (sorted).
pub fn find_existing_generations(instance_root: &Path) -> Vec<u64> {
    let Ok(entries) = fs::read_dir(instance_root) else { return Vec::new() };
    let mut gens: Vec<u64> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let s = name.to_str()?;
            let num = s.strip_prefix("gen-")?.parse::<u64>().ok()?;
            e.path().is_dir().then_some(num)
        })
        .collect();
    gens.sort_unstable();
    gens
}

/// Idempotently adopt or import a legacy v0.2.x `YORI_APP_HOME` / `YORI_CONFIG_HOME`
/// sandbox into `YORI_HOME/sandbox/` when `active.json` does not exist yet.
/// Never deletes `YORI_CONFIG_HOME/sandbox.toml` (so `yori-app` can still read
/// its legacy sidebar visibility preference once).
pub fn ensure_migrated_state(
    paths: &SandboxPaths,
    is_legacy_live: impl Fn(&Path) -> bool,
) -> Result<ActiveState, SandboxError> {
    let active_path = paths.active_state_file();
    if let Some(existing) = ActiveState::load(&active_path)? {
        return Ok(existing);
    }
    check_no_orphaned_generations(paths)?;
    import_legacy_config_if_needed(paths)?;

    let Some(legacy_dir) = paths.legacy_instance_dir().filter(|d| d.is_dir()) else {
        return Ok(ActiveState::default());
    };
    if !is_legacy_live(&legacy_dir) && !legacy_dir.join("disk.img").is_file() {
        return Ok(ActiveState::default());
    }
    adopt_legacy_instance(paths, legacy_dir, &active_path)
}

fn check_no_orphaned_generations(paths: &SandboxPaths) -> Result<(), SandboxError> {
    if let Some(&max_gen) = find_existing_generations(&paths.instance_root()).last() {
        return Err(SandboxError::RecoveryRequired(format!(
            "sandbox metadata (active.json) is missing while generation gen-{max_gen} exists on disk; run Reset disk to recover"
        )));
    }
    Ok(())
}

fn adopt_legacy_instance(
    paths: &SandboxPaths,
    legacy_dir: PathBuf,
    active_path: &Path,
) -> Result<ActiveState, SandboxError> {
    // Adopt in place for both live and stopped legacy instances so large APFS
    // CoW disks and open sockets are never copied unnecessarily; ResetDisk
    // cleanly transitions subsequent instances into `instances/default/gen-N`.
    if !paths.config_file().is_file() {
        // Legacy disk exists without a readable config: fail closed to offline
        // so a previously offline VM never silently reconnects with internet.
        let safe = SandboxConfig { network: crate::config::NetworkMode::Offline, ..SandboxConfig::default() };
        safe.save(&paths.config_file())?;
    }
    let state = ActiveState {
        format: InstanceFormat::LegacyDirectBoot,
        active_generation: Some(1),
        next_generation: 2,
        legacy_dir: Some(legacy_dir),
        ..ActiveState::default()
    };
    state.save(active_path)?;
    Ok(state)
}

fn import_legacy_config_if_needed(paths: &SandboxPaths) -> Result<(), SandboxError> {
    let dst = paths.config_file();
    if dst.is_file() {
        return Ok(());
    }
    let Some(legacy_cfg) = paths.legacy_config_file().filter(|p| p.is_file()) else {
        return Ok(());
    };
    // Fail closed to offline if the legacy config cannot be read or parsed.
    let (mut cfg, _) = SandboxConfig::load(&legacy_cfg);
    // Preserve explicit non-default CPU/RAM limits from pre-auto legacy configs
    // as Manual, while upgrading default-sized configs seamlessly to Auto.
    let has_mode = fs::read_to_string(&legacy_cfg)
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .is_some_and(|tbl| tbl.contains_key("resource_mode"));
    if !has_mode && (cfg.cpus != crate::config::DEFAULT_CPUS || cfg.memory_mib != crate::config::DEFAULT_MEMORY_MIB) {
        cfg.resource_mode = crate::resources::ResourceMode::Manual;
    }
    cfg.save(&dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_counter_stays_monotonic_across_reset() {
        let mut s = ActiveState::default();
        assert_eq!(s.allocate_generation(), 1);
        assert_eq!(s.next_generation, 2);
        s.active_generation = None;
        assert_eq!(s.allocate_generation(), 2);
        assert_eq!(s.next_generation, 3);
    }

    #[test]
    fn adopts_legacy_v02_instance_and_imports_config_without_deleting_legacy_toml() {
        let root = std::env::temp_dir().join(format!("yori-sb-mig-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let yori_home = root.join("yori-home");
        let app_home = root.join("app-home");
        let cfg_home = root.join("cfg-home");
        let legacy_inst = app_home.join("sandbox").join("default");
        fs::create_dir_all(&legacy_inst).unwrap();
        fs::create_dir_all(&cfg_home).unwrap();
        fs::write(legacy_inst.join("disk.img"), b"legacy-ext4").unwrap();
        fs::write(cfg_home.join("sandbox.toml"), "enabled = true\nnetwork = \"offline\"\ncpus = 6\n").unwrap();

        let paths = SandboxPaths {
            yori_home,
            legacy_app_home: Some(app_home),
            legacy_config_home: Some(cfg_home.clone()),
            user_home: Some(root.clone()),
            updater_dir: None,
        };
        let state = ensure_migrated_state(&paths, |_| false).unwrap();
        assert_eq!(state.active_generation, Some(1));
        assert_eq!(state.next_generation, 2);
        assert_eq!(state.legacy_dir, Some(legacy_inst));
        assert!(cfg_home.join("sandbox.toml").is_file(), "legacy sandbox.toml preserved for app visibility");
        let (imported, problems) = SandboxConfig::load(&paths.config_file());
        assert!(problems.is_empty());
        assert_eq!(imported.cpus, 6);
        assert_eq!(imported.resource_mode, crate::resources::ResourceMode::Manual);
        assert_eq!(imported.network, crate::config::NetworkMode::Offline);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_disk_without_config_fails_closed_to_offline() {
        let root = std::env::temp_dir().join(format!("yori-sb-mig-off-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let yori_home = root.join("yori-home");
        let app_home = root.join("app-home");
        let legacy_inst = app_home.join("sandbox").join("default");
        fs::create_dir_all(&legacy_inst).unwrap();
        fs::write(legacy_inst.join("disk.img"), b"legacy-ext4").unwrap();

        let paths = SandboxPaths {
            yori_home,
            legacy_app_home: Some(app_home),
            legacy_config_home: None,
            user_home: Some(root.clone()),
            updater_dir: None,
        };
        let state = ensure_migrated_state(&paths, |_| false).unwrap();
        assert_eq!(state.active_generation, Some(1));
        let (cfg, _) = SandboxConfig::load(&paths.config_file());
        assert_eq!(cfg.network, crate::config::NetworkMode::Offline);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_active_json_with_orphaned_generation_requires_recovery() {
        let root = std::env::temp_dir().join(format!("yori-sb-orphan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let paths = SandboxPaths::for_daemon(root.join("yori-home"), None, None, Some(root.clone()), None);
        let gen1 = paths.generation_dir(1);
        fs::create_dir_all(&gen1).unwrap();
        fs::write(gen1.join("disk.img"), b"populated-disk").unwrap();

        let err = ensure_migrated_state(&paths, |_| false).expect_err("must not silently reuse gen-1");
        assert!(matches!(err, SandboxError::RecoveryRequired(_)), "unexpected error: {err}");
        assert_eq!(find_existing_generations(&paths.instance_root()), vec![1]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn load_identity_rejects_mismatched_generation_and_enrolled_key() {
        let root = std::env::temp_dir().join(format!("yori-sb-gen-id-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let paths = SandboxPaths::for_daemon(root.join("yori-home"), None, None, Some(root.clone()), None);
        let key = yori_net::DeviceKey::generate().unwrap().public();
        let other = yori_net::DeviceKey::generate().unwrap().public();
        let mut state = ActiveState::default();
        let g = state.allocate_generation();
        assert_eq!(g, 1);
        let id = PersistedSandboxIdentity {
            generation: 2,
            public_key: key.to_string(),
            fingerprint: key.fingerprint().hex(),
        };
        state.save_identity(&paths, &id).unwrap();
        assert!(matches!(state.load_identity(&paths), IdentityLoad::Corrupt(_)));

        let matching = PersistedSandboxIdentity { generation: 1, ..id };
        state.save_identity(&paths, &matching).unwrap();
        state.enrolled_public_key = Some(other.to_string());
        assert!(matches!(state.load_identity(&paths), IdentityLoad::Corrupt(_)));

        state.enrolled_public_key = Some(key.to_string());
        assert!(matches!(state.load_identity(&paths), IdentityLoad::Valid(_)));
        let _ = fs::remove_dir_all(&root);
    }
}
