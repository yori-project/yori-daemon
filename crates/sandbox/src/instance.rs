//! Durable sandbox instance generations, lifecycle intents, operation outcomes,
//! and backward-compatible v0.2.x legacy migration/adoption (Phase 1).

use crate::config::{SandboxPaths, atomic_write_private};
use crate::identity::{IdentityLoad, PersistedSandboxIdentity, load_persisted_identity_at, save_persisted_identity_at};
use crate::provider::SandboxError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Current schema version of `active.json`.
pub const ACTIVE_STATE_SCHEMA: u32 = 1;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstanceFormat {
    #[default]
    LegacyDirectBoot,
    UefiCloud,
}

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
        #[serde(default)]
        sweep_generations: Vec<u64>,
        /// Per-generation persisted public keys captured when the reset sweep
        /// was confirmed, used on crash recovery to reject swapped directories.
        #[serde(default)]
        sweep_identities: Vec<(u64, String)>,
        #[serde(default)]
        orphan_only: bool,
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
    /// True only when `active.json` was written before legacy `sandbox.toml`
    /// finished importing (e.g. `Stop` while legacy config was malformed).
    /// Once `false`, missing `config.toml` fails closed without re-importing
    /// obsolete legacy permissions.
    #[serde(default)]
    pub legacy_config_pending: bool,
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
            legacy_config_pending: false,
            intent: None,
            next_operation_id: 1,
            active_operation: None,
            enrolled_public_key: None,
            last_operation: None,
        }
    }
}

impl ActiveState {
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
        if state.legacy_dir.is_some() && state.active_generation.is_none() {
            return Err(SandboxError::RecoveryRequired(
                "sandbox active.json references a legacy instance without an active_generation; inspect active.json before resetting".into(),
            ));
        }
        validate_active_counters(&state)?;
        Ok(Some(state))
    }

    pub fn save(&self, path: &Path) -> Result<(), SandboxError> {
        let bytes =
            serde_json::to_vec_pretty(self).map_err(|e| SandboxError::Io(format!("encode active.json: {e}")))?;
        atomic_write_private(path, &bytes)
    }

    pub fn allocate_generation(&mut self) -> u64 {
        let generation = self.next_generation.max(1);
        self.next_generation = generation.saturating_add(1);
        self.active_generation = Some(generation);
        self.legacy_dir = None;
        generation
    }

    pub fn active_dir(&self, paths: &SandboxPaths) -> Option<PathBuf> {
        let gen_id = self.active_generation?;
        Some(self.legacy_dir.clone().unwrap_or_else(|| paths.generation_dir(gen_id)))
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
                self.ensure_next_generation_free(paths)?;
                self.allocate_generation()
            }
        };
        let dir = self.active_dir(paths).unwrap_or_else(|| paths.generation_dir(generation));
        let disk_exists = SandboxPaths::disk_image_in(&dir).is_file();
        if (self.enrolled_public_key.is_some() || self.legacy_dir.is_some()) && !disk_exists {
            return Err(SandboxError::RecoveryRequired(
                "sandbox disk for existing generation is missing; run Reset disk to recreate safely".into(),
            ));
        }
        let already_fresh = is_fresh_first_boot(self);
        self.intent = Some(LifecycleIntent::Starting { generation, fresh_generation: already_fresh || !disk_exists });
        self.save(&paths.active_state_file())?;
        Ok((generation, dir))
    }

    fn ensure_next_generation_free(&self, paths: &SandboxPaths) -> Result<(), SandboxError> {
        let existing = try_find_existing_generations(&paths.instance_root())?;
        if existing.iter().any(|&g| g >= self.next_generation) || paths.generation_dir(self.next_generation).exists() {
            return Err(SandboxError::RecoveryRequired(
                "sandbox metadata is behind existing generation directories on disk; run Reset disk to recover safely"
                    .into(),
            ));
        }
        Ok(())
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
    if !try_stale_orphan_generations(state, paths)?.is_empty() {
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

/// True when any active or orphaned generation directory currently holds `disk.img`
/// (or when metadata inspection fails with a non-NotFound error, failing closed).
pub(crate) fn has_existing_disk(paths: &SandboxPaths, active: Option<&ActiveState>) -> bool {
    if active.and_then(|a| a.active_dir(paths)).is_some_and(|d| disk_exists_or_inaccessible(&d)) {
        return true;
    }
    match try_find_existing_generations(&paths.instance_root()) {
        Ok(gens) => gens.into_iter().any(|g| disk_exists_or_inaccessible(&paths.generation_dir(g))),
        Err(_) => true,
    }
}

fn disk_exists_or_inaccessible(dir: &Path) -> bool {
    match fs::metadata(SandboxPaths::disk_image_in(dir)) {
        Ok(m) => m.is_file(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => true,
    }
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

/// Scan `instance_root` for any existing `gen-<N>` directories (sorted),
/// returning `Ok(vec![])` only when `instance_root` does not exist and
/// propagating permission/I/O errors instead of assuming no disks exist.
pub fn try_find_existing_generations(instance_root: &Path) -> Result<Vec<u64>, SandboxError> {
    let entries = match fs::read_dir(instance_root) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(SandboxError::Io(format!("read sandbox instance dir {}: {e}", instance_root.display()))),
    };
    let mut gens = Vec::new();
    for entry in entries {
        if let Some(gen_id) = parse_generation_dir_entry(entry, instance_root)? {
            gens.push(gen_id);
        }
    }
    gens.sort_unstable();
    Ok(gens)
}

pub(crate) fn parse_generation_dir_entry(
    entry: std::io::Result<fs::DirEntry>,
    instance_root: &Path,
) -> Result<Option<u64>, SandboxError> {
    let entry = entry.map_err(|e| SandboxError::Io(format!("read entry in {}: {e}", instance_root.display())))?;
    let fname = entry.file_name();
    let Some(gen_id) = parse_canonical_generation_name(&fname, instance_root)? else {
        return Ok(None);
    };
    let ft = match entry.file_type() {
        Ok(ft) => ft,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(SandboxError::Io(format!("stat {}: {e}", entry.path().display()))),
    };
    if ft.is_symlink() {
        return Err(SandboxError::RecoveryRequired(format!(
            "sandbox generation entry '{}' in {} is a symlink; inspect or remove it before resetting",
            fname.to_string_lossy(),
            instance_root.display()
        )));
    }
    Ok(ft.is_dir().then_some(gen_id))
}

fn parse_canonical_generation_name(fname: &std::ffi::OsStr, instance_root: &Path) -> Result<Option<u64>, SandboxError> {
    if !fname.as_encoded_bytes().starts_with(b"gen-") {
        return Ok(None);
    }
    let parsed = fname.to_str().and_then(|n| {
        n.strip_prefix("gen-")?.parse::<u64>().ok().filter(|&g| g > 0 && g < u64::MAX && n == format!("gen-{g}"))
    });
    parsed.map(Some).ok_or_else(|| {
        SandboxError::RecoveryRequired(format!(
            "unexpected noncanonical sandbox generation entry '{}' in {}; inspect or remove it before resetting",
            fname.to_string_lossy(),
            instance_root.display()
        ))
    })
}

/// Best-effort wrapper around [`try_find_existing_generations`] for non-security callers.
pub fn find_existing_generations(instance_root: &Path) -> Vec<u64> {
    try_find_existing_generations(instance_root).unwrap_or_default()
}

/// Generations on disk that are orphaned relative to `state`, propagating I/O errors.
pub fn try_stale_orphan_generations(state: &ActiveState, paths: &SandboxPaths) -> Result<Vec<u64>, SandboxError> {
    Ok(try_find_existing_generations(&paths.instance_root())?
        .into_iter()
        .filter(|&g| state.active_generation.is_none() || state.legacy_dir.is_some() || g >= state.next_generation)
        .collect())
}

/// Generations on disk that are orphaned relative to `state` (stale metadata).
pub fn stale_orphan_generations(state: &ActiveState, paths: &SandboxPaths) -> Vec<u64> {
    try_stale_orphan_generations(state, paths).unwrap_or_default()
}

pub use crate::migration::{
    detect_legacy_instance, detect_legacy_instance_with_lock, discover_legacy_identity_key, ensure_migrated_state,
    has_pending_legacy_config, inspect_active_state, pending_legacy_config_problem, validate_persisted_legacy_dir,
};

fn validate_active_counters(state: &ActiveState) -> Result<(), SandboxError> {
    if state.active_generation == Some(0) {
        return Err(SandboxError::RecoveryRequired(
            "sandbox active.json contains invalid generation 0; inspect or reset active.json".into(),
        ));
    }
    let exhausted = state.next_generation == u64::MAX
        || state.active_generation == Some(u64::MAX)
        || state.next_operation_id == u64::MAX
        || state.active_operation.is_some_and(|(id, _)| id == u64::MAX)
        || state.last_operation.as_ref().is_some_and(|o| o.id == u64::MAX);
    if exhausted {
        return Err(SandboxError::RecoveryRequired(
            "sandbox active.json contains an exhausted counter; inspect or reset active.json".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "instance_tests.rs"]
mod tests;
