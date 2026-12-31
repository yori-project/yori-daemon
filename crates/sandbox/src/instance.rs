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
        /// True only when creating a brand-new disk with no prior identity.
        #[serde(default)]
        fresh_generation: bool,
    },
    Resetting {
        generation: u64,
        public_key: Option<String>,
        #[serde(default)]
        extra_public_keys: Vec<String>,
        /// Generations to stop and wipe during missing-`active.json` recovery.
        #[serde(default)]
        sweep_generations: Vec<u64>,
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
    /// Strictly monotonic counter; incremented on every new disk creation.
    pub next_generation: u64,
    pub active_generation: Option<u64>,
    /// Set when adopting a live v0.2.x legacy supervisor in place.
    #[serde(default)]
    pub legacy_dir: Option<PathBuf>,
    #[serde(default)]
    pub intent: Option<LifecycleIntent>,
    /// Next operation ID to allocate (persisted before `Accepted`).
    #[serde(default)]
    pub next_operation_id: u64,
    /// In-flight lifecycle operation recorded before returning `Accepted`.
    #[serde(default)]
    pub active_operation: Option<(u64, OperationKind)>,
    /// Enrolled sandbox public key persisted independently of `identity.json`.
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

    /// Load the active generation's identity (`identity.json` or legacy `state.json`).
    pub fn load_identity(&self, paths: &SandboxPaths) -> IdentityLoad {
        let Some(dir) = self.active_dir(paths) else { return IdentityLoad::Missing };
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
        if self.enrolled_public_key.as_deref().is_some_and(|e| e != id.public_key) {
            return IdentityLoad::Corrupt("sandbox identity key disagrees with enrolled active state".into());
        }
        IdentityLoad::Valid(id)
    }

    /// Validate an active generation or allocate a fresh one without reusing
    /// any existing `gen-*` directory, then persist `LifecycleIntent::Starting`.
    pub fn prepare_starting_generation(&mut self, paths: &SandboxPaths) -> Result<(u64, PathBuf), SandboxError> {
        let generation = match self.active_generation {
            Some(g) => g,
            None => {
                if find_existing_generations(&paths.instance_root()).iter().any(|&g| g >= self.next_generation)
                    || paths.generation_dir(self.next_generation).exists()
                {
                    return Err(SandboxError::RecoveryRequired(
                        "sandbox metadata is behind existing generation directories on disk; run Reset disk to recover safely"
                            .into(),
                    ));
                }
                self.allocate_generation()
            }
        };
        let dir = self.active_dir(paths).unwrap_or_else(|| paths.generation_dir(generation));
        let disk_exists = SandboxPaths::disk_image_in(&dir).is_file();
        if self.enrolled_public_key.is_some() && !disk_exists {
            return Err(SandboxError::RecoveryRequired(
                "sandbox disk for enrolled generation is missing; run Reset disk to recreate safely".into(),
            ));
        }
        let already_fresh = self.enrolled_public_key.is_none()
            && matches!(
                self.intent,
                Some(LifecycleIntent::Starting { generation: g, fresh_generation: true }) if g == generation
            );
        let fresh_generation = already_fresh || !disk_exists;
        self.intent = Some(LifecycleIntent::Starting { generation, fresh_generation });
        self.save(&paths.active_state_file())?;
        Ok((generation, dir))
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

/// Verify `state` has no unfinished reset intent, stale orphan dirs, or corrupt identity.
pub(crate) fn validate_startable_state(state: &ActiveState, paths: &SandboxPaths) -> Result<(), SandboxError> {
    if matches!(state.intent, Some(LifecycleIntent::Resetting { .. })) {
        return Err(SandboxError::RecoveryRequired(
            "previous sandbox disk reset did not finish; run Reset disk to complete recovery".into(),
        ));
    }
    if !stale_orphan_generations(state, paths).is_empty() {
        return Err(SandboxError::RecoveryRequired(
            "sandbox metadata is behind existing generation directories on disk; run Reset disk to recover safely"
                .into(),
        ));
    }
    if let IdentityLoad::Corrupt(why) = state.load_identity(paths) {
        return Err(SandboxError::Config(format!("corrupt sandbox identity ({why}); use Reset disk")));
    }
    Ok(())
}

/// True when any active or orphaned generation directory currently holds `disk.img`.
pub(crate) fn has_existing_disk(paths: &SandboxPaths, active: Option<&ActiveState>) -> bool {
    if active.and_then(|a| a.active_dir(paths)).is_some_and(|d| SandboxPaths::disk_image_in(&d).is_file()) {
        return true;
    }
    find_existing_generations(&paths.instance_root())
        .into_iter()
        .any(|g| SandboxPaths::disk_image_in(&paths.generation_dir(g)).is_file())
}

/// Surface `IdentityMismatch` when a disk exists outside first-boot without `identity.json`.
pub(crate) fn check_disk_identity_status(
    state: &ActiveState,
    paths: &SandboxPaths,
    disk_exists: bool,
) -> Option<crate::provider::SandboxStatus> {
    (disk_exists && !is_fresh_first_boot(state) && matches!(state.load_identity(paths), IdentityLoad::Missing)).then(
        || {
            crate::provider::SandboxStatus::with_phase(
                crate::provider::SandboxPhase::IdentityMismatch,
                "sandbox disk exists without a verified identity.json; use Reset disk to recreate safely",
            )
        },
    )
}

/// True when `state` is in its first-boot window before `identity.json` exists.
pub(crate) fn is_fresh_first_boot(state: &ActiveState) -> bool {
    state.enrolled_public_key.is_none()
        && matches!(
            state.intent,
            Some(LifecycleIntent::Starting { generation, fresh_generation: true })
            if state.active_generation == Some(generation)
        )
}

/// Scan `instance_root` for any existing `gen-<N>` directories (sorted).
pub fn find_existing_generations(instance_root: &Path) -> Vec<u64> {
    let Ok(entries) = fs::read_dir(instance_root) else { return Vec::new() };
    let mut gens: Vec<u64> = entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_prefix("gen-")?.parse::<u64>().ok().filter(|_| e.path().is_dir()))
        .collect();
    gens.sort_unstable();
    gens
}

/// Generations on disk that are orphaned relative to `state` (stale metadata).
pub fn stale_orphan_generations(state: &ActiveState, paths: &SandboxPaths) -> Vec<u64> {
    find_existing_generations(&paths.instance_root())
        .into_iter()
        .filter(|&g| state.active_generation.is_none() || g >= state.next_generation)
        .collect()
}

/// Idempotently adopt or import a legacy v0.2.x sandbox into `YORI_HOME/sandbox/`.
pub fn ensure_migrated_state(
    paths: &SandboxPaths,
    is_legacy_live: impl Fn(&Path) -> bool,
) -> Result<ActiveState, SandboxError> {
    let active_path = paths.active_state_file();
    if let Some(existing) = ActiveState::load(&active_path)? {
        validate_persisted_legacy_dir(&existing, paths)?;
        return Ok(existing);
    }
    check_no_orphaned_generations(paths)?;
    import_legacy_config_if_needed(paths)?;

    let Some(legacy_dir) = paths.legacy_instance_dir() else { return Ok(ActiveState::default()) };
    if !inspect_path_kind(&legacy_dir, true)?
        || (!is_legacy_live(&legacy_dir) && !inspect_path_kind(&legacy_dir.join("disk.img"), false)?)
    {
        return Ok(ActiveState::default());
    }
    adopt_legacy_instance(paths, legacy_dir, &active_path)
}

fn inspect_path_kind(path: &Path, want_dir: bool) -> Result<bool, SandboxError> {
    match fs::metadata(path) {
        Ok(meta) => Ok(if want_dir { meta.is_dir() } else { meta.is_file() }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(SandboxError::Io(format!("inspect {}: {e}", path.display()))),
    }
}

/// Ensure a persisted `legacy_dir` belongs to this daemon home before reading it.
pub fn validate_persisted_legacy_dir(state: &ActiveState, paths: &SandboxPaths) -> Result<(), SandboxError> {
    let Some(legacy) = state.legacy_dir.as_deref() else { return Ok(()) };
    if paths.legacy_instance_dir().as_deref().is_some_and(|allowed| same_or_canonical(legacy, allowed)) {
        return Ok(());
    }
    Err(SandboxError::Config(
        "persisted legacy sandbox path does not belong to this home; restore YORI_APP_HOME or inspect active.json before resetting".into(),
    ))
}

fn same_or_canonical(a: &Path, b: &Path) -> bool {
    a == b || matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(ca), Ok(cb)) if ca == cb)
}

fn check_no_orphaned_generations(paths: &SandboxPaths) -> Result<(), SandboxError> {
    let Some(&max_gen) = find_existing_generations(&paths.instance_root()).last() else { return Ok(()) };
    Err(SandboxError::RecoveryRequired(format!(
        "sandbox metadata (active.json) is missing while generation gen-{max_gen} exists on disk; run Reset disk to recover"
    )))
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
    // Fail closed to offline if the legacy config cannot be read, cannot be
    // parsed, or omits `network` while a legacy disk already exists.
    let loaded = SandboxConfig::load_detailed(&legacy_cfg);
    let mut cfg = loaded.config;
    let legacy_disk_exists = paths.legacy_instance_dir().is_some_and(|d| d.join("disk.img").is_file());
    if !loaded.has_network && legacy_disk_exists {
        cfg.network = crate::config::NetworkMode::Offline;
    }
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
#[path = "instance_tests.rs"]
mod tests;
