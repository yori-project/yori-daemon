//! Confirmed stopped-generation wiping and orphaned-generation cleanup with
//! atomic operation-outcome persistence in `active.json`.

use crate::SandboxManager;
use crate::instance::{self, ActiveState, LifecycleIntent, OperationKind, OperationOutcome};
use crate::provider::{SandboxError, SandboxStatus};
use crate::{macos_locks, macos_runtime};

/// Exact reset reservation verified under `sandbox.lock` immediately before
/// deleting files, preventing a replaced `active.json` from altering sweep targets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExpectedResetWipe {
    pub active_generation: Option<u64>,
    pub operation_id: Option<u64>,
    pub expected_intent: Option<Option<LifecycleIntent>>,
}

/// Confirmed non-active legacy v0.2.x sandbox target pinned during an
/// `--all-generations` reset so automatic recovery never sweeps an
/// unconfirmed or relocated `YORI_APP_HOME` legacy disk.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SweptLegacyTarget {
    pub dir: std::path::PathBuf,
    #[serde(default)]
    pub public_key: Option<String>,
}

/// Compute the next durable generation floor (`max_gen + 1`), rejecting
/// exhausted `u64::MAX` floors before persisting unreadable metadata.
pub fn next_generation_floor(max_gen: u64) -> Result<u64, SandboxError> {
    let floor = max_gen.saturating_add(1).max(1);
    if floor == u64::MAX {
        return Err(SandboxError::RecoveryRequired(
            "sandbox generation counter is exhausted; remove the extreme gen-* directory before resetting".into(),
        ));
    }
    Ok(floor)
}

impl SandboxManager {
    /// Remove the confirmed stopped generation directory (or recover orphaned
    /// `gen-*` directories when `active.json` was lost) and clear reset state.
    pub fn wipe_stopped_generation(&self, expected_generation: Option<u64>) -> Result<SandboxStatus, SandboxError> {
        self.wipe_stopped_generation_with_outcome(expected_generation, None)
    }

    /// Acquire the exclusive cross-process instance lock (`sandbox.lock`) with
    /// bounded timeout and daemon-shutdown cancellation.
    pub fn acquire_instance_lock(&self) -> Result<macos_locks::InstanceLock, SandboxError> {
        macos_locks::acquire_instance_lock_cancellable(
            &self.paths.instance_root(),
            &self.cancelled,
            macos_locks::INSTANCE_LOCK_TIMEOUT,
        )
    }

    /// Same as [`Self::wipe_stopped_generation`], atomically recording `completed`
    /// and clearing `active_operation` in the same `active.json` write as clearing
    /// `intent` so a crash immediately afterward never marks the reset failed.
    pub fn wipe_stopped_generation_with_outcome(
        &self,
        expected_generation: Option<u64>,
        completed: Option<OperationOutcome>,
    ) -> Result<SandboxStatus, SandboxError> {
        let lock = self.acquire_instance_lock()?;
        self.wipe_stopped_generation_locked(&lock, expected_generation, completed)
    }

    /// Same as [`Self::wipe_stopped_generation_with_outcome`] when the caller
    /// already holds `sandbox.lock` outside any in-process disk-commit fence.
    pub fn wipe_stopped_generation_locked(
        &self,
        lock: &macos_locks::InstanceLock,
        expected_generation: Option<u64>,
        completed: Option<OperationOutcome>,
    ) -> Result<SandboxStatus, SandboxError> {
        let expected = ExpectedResetWipe { active_generation: expected_generation, ..Default::default() };
        self.wipe_stopped_generation_verified_locked(lock, &expected, completed)
    }

    /// Same as [`Self::wipe_stopped_generation_locked`], additionally pinning
    /// the accepted operation ID and exact [`LifecycleIntent`] under `sandbox.lock`.
    pub fn wipe_stopped_generation_verified_locked(
        &self,
        _lock: &macos_locks::InstanceLock,
        expected: &ExpectedResetWipe,
        completed: Option<OperationOutcome>,
    ) -> Result<SandboxStatus, SandboxError> {
        let Some(mut state) = self.load_state_for_wipe(expected.requires_existing_state())? else {
            return self.wipe_orphaned_generations(completed);
        };
        verify_expected_wipe_state(&state, expected)?;
        self.advance_generation_floor(&mut state)?;
        self.remove_reset_targets(&state)?;
        macos_runtime::clear_reset_state(&mut state);
        apply_completed_outcome(&mut state, completed);
        state.save(&self.paths.active_state_file())?;
        Ok(self.status())
    }

    fn load_state_for_wipe(&self, require_state: bool) -> Result<Option<ActiveState>, SandboxError> {
        match self.inspect_active_state() {
            Ok(s) => Ok(Some(s)),
            Err(SandboxError::RecoveryRequired(_)) if !self.paths.active_state_file().exists() => {
                if require_state {
                    return Err(SandboxError::Config(
                        "sandbox metadata disappeared before disk wipe; refresh and retry Reset disk".into(),
                    ));
                }
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }

    fn advance_generation_floor(&self, state: &mut ActiveState) -> Result<(), SandboxError> {
        let gens = instance::try_find_existing_generations(&self.paths.instance_root())?;
        let mut max_gen = gens.last().copied().unwrap_or(0);
        if let Some(active_gen) = state.active_generation {
            max_gen = max_gen.max(active_gen);
        }
        if let Some(LifecycleIntent::Resetting { generation, sweep_generations, .. }) = &state.intent {
            max_gen = max_gen.max(*generation);
            if let Some(&max_sweep) = sweep_generations.iter().max() {
                max_gen = max_gen.max(max_sweep);
            }
        }
        let floor = next_generation_floor(max_gen)?;
        if state.next_generation < floor {
            state.next_generation = floor;
            state.save(&self.paths.active_state_file())?;
        }
        Ok(())
    }

    fn remove_reset_targets(&self, state: &ActiveState) -> Result<(), SandboxError> {
        self.remove_active_reset_target(state)?;
        let Some(LifecycleIntent::Resetting {
            generation,
            public_key,
            sweep_generations,
            sweep_identities,
            orphan_only,
            sweep_legacy,
            ..
        }) = &state.intent
        else {
            return Ok(());
        };
        for &gen_id in sweep_generations {
            let expected_key =
                crate::reset_fs::sweep_expected_key(gen_id, *generation, *orphan_only, public_key, sweep_identities);
            let policy =
                crate::reset_fs::WipeIdentityPolicy::ConfirmedOnDisk { expected_gen: Some(gen_id), expected_key };
            crate::reset_fs::remove_verified_generation_files(&self.paths.generation_dir(gen_id), false, policy)?;
        }
        self.remove_swept_legacy_dir(state, sweep_legacy.as_ref())
    }

    fn remove_active_reset_target(&self, state: &ActiveState) -> Result<(), SandboxError> {
        let Some(dir) = state.active_dir(&self.paths) else { return Ok(()) };
        let is_legacy = state.legacy_dir.is_some();
        let expected_gen = (!is_legacy).then_some(state.active_generation).flatten();
        let policy = match &state.intent {
            Some(LifecycleIntent::Resetting { public_key, active_disk_verified, .. }) => {
                let expected_key = public_key.as_deref().or(state.enrolled_public_key.as_deref());
                if *active_disk_verified {
                    crate::reset_fs::WipeIdentityPolicy::ConfirmedOnDisk { expected_gen, expected_key }
                } else {
                    crate::reset_fs::WipeIdentityPolicy::AllowMissingOnDisk { expected_gen, expected_key }
                }
            }
            _ => match state.enrolled_public_key.as_deref() {
                Some(k) => {
                    crate::reset_fs::WipeIdentityPolicy::AllowMissingOnDisk { expected_gen, expected_key: Some(k) }
                }
                None => return crate::reset_fs::remove_generation_files(&dir, is_legacy),
            },
        };
        crate::reset_fs::remove_verified_generation_files(&dir, is_legacy, policy)
    }

    fn remove_swept_legacy_dir(
        &self,
        state: &ActiveState,
        sweep_legacy: Option<&SweptLegacyTarget>,
    ) -> Result<(), SandboxError> {
        let Some(target) = sweep_legacy else { return Ok(()) };
        if state.legacy_dir.is_some() {
            return Ok(());
        }
        if self.paths.legacy_instance_dir().as_deref() != Some(target.dir.as_path()) {
            return Err(SandboxError::RecoveryRequired(
                "swept legacy sandbox directory does not match current YORI_APP_HOME; inspect active.json before resetting"
                    .into(),
            ));
        }
        if crate::migration::detect_legacy_instance_with_lock(&self.paths)?.is_some() {
            let policy = crate::reset_fs::WipeIdentityPolicy::ConfirmedOnDisk {
                expected_gen: None,
                expected_key: target.public_key.as_deref(),
            };
            crate::reset_fs::remove_verified_generation_files(&target.dir, true, policy)?;
        }
        Ok(())
    }

    fn wipe_orphaned_generations(&self, completed: Option<OperationOutcome>) -> Result<SandboxStatus, SandboxError> {
        let gens = instance::try_find_existing_generations(&self.paths.instance_root())?;
        let legacy_dir = crate::migration::detect_legacy_instance_with_lock(&self.paths)?;
        let mut recovery = self.build_orphan_recovery_state(&gens, legacy_dir.clone())?;
        recovery.save(&self.paths.active_state_file())?;
        if let Some(dir) = &legacy_dir {
            macos_runtime::remove_generation_files(dir, true)?;
        }
        for gen_id in &gens {
            macos_runtime::remove_generation_files(&self.paths.generation_dir(*gen_id), false)?;
        }
        macos_runtime::clear_reset_state(&mut recovery);
        apply_completed_outcome(&mut recovery, completed);
        recovery.save(&self.paths.active_state_file())?;
        Ok(self.status())
    }

    /// Scan `instance_root` for valid persisted generation keys even when a
    /// malformed or symlinked sibling directory is present, returning both all
    /// discovered keys and the first scan error (if any) so callers still block
    /// valid keys AND surface the incomplete scan.
    pub fn scan_persisted_generation_keys(&self) -> (Vec<String>, Option<String>) {
        let root = self.paths.instance_root();
        let entries = match std::fs::read_dir(&root) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Vec::new(), None),
            Err(e) => return (Vec::new(), Some(format!("read sandbox instance dir {}: {e}", root.display()))),
        };
        let (mut keys, mut scan_err) = (Vec::new(), None);
        for entry in entries {
            match instance::parse_generation_dir_entry(entry, &root) {
                Ok(Some(gen_id)) => {
                    let id_path = self.paths.generation_dir(gen_id).join("identity.json");
                    if let crate::IdentityLoad::Valid(id) = crate::load_persisted_identity_at(&id_path) {
                        keys.push(id.public_key);
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    if scan_err.is_none() {
                        scan_err = Some(err.to_string());
                    }
                }
            }
        }
        (keys, scan_err)
    }

    fn build_orphan_recovery_state(
        &self,
        gens: &[u64],
        legacy_dir: Option<std::path::PathBuf>,
    ) -> Result<ActiveState, SandboxError> {
        let max_gen = gens.last().copied();
        let legacy_config_pending = crate::migration::has_pending_legacy_config(&self.paths).unwrap_or(true);
        let mut sweep_identities = Vec::new();
        for &g in gens {
            match self.load_generation_identity(g) {
                crate::IdentityLoad::Valid(id) => {
                    sweep_identities.push((g, id.public_key));
                }
                crate::IdentityLoad::Corrupt(why) if why.contains("declares generation") => {
                    return Err(SandboxError::RecoveryRequired(why));
                }
                crate::IdentityLoad::Missing | crate::IdentityLoad::Corrupt(_) => {}
            }
        }
        if let Some(dir) = legacy_dir {
            let legacy_key = match crate::identity::load_legacy_dir_identity_for_reset(&dir) {
                crate::IdentityLoad::Valid(id) => Some(id.public_key),
                crate::IdentityLoad::Corrupt(why) if why.contains("disagrees") => {
                    return Err(SandboxError::RecoveryRequired(format!(
                        "{why}; inspect legacy identity files before resetting"
                    )));
                }
                crate::IdentityLoad::Missing | crate::IdentityLoad::Corrupt(_) => None,
            };
            let extra_public_keys = sweep_identities
                .iter()
                .map(|(_, k)| k)
                .filter(|k| legacy_key.as_deref() != Some(k.as_str()))
                .cloned()
                .collect();
            let active_disk_verified = legacy_key.is_some();
            return Ok(ActiveState {
                next_generation: next_generation_floor(max_gen.unwrap_or(0).max(1))?,
                active_generation: Some(1),
                legacy_dir: Some(dir),
                legacy_config_pending,
                intent: Some(LifecycleIntent::Resetting {
                    generation: 1,
                    public_key: legacy_key,
                    extra_public_keys,
                    sweep_generations: gens.to_vec(),
                    sweep_identities,
                    orphan_only: false,
                    sweep_legacy: None,
                    active_disk_verified,
                }),
                ..ActiveState::default()
            });
        }
        let primary_key =
            max_gen.and_then(|g| sweep_identities.iter().find(|(id, _)| *id == g).map(|(_, k)| k.clone()));
        let extra_public_keys = sweep_identities
            .iter()
            .map(|(_, k)| k)
            .filter(|k| primary_key.as_deref() != Some(k.as_str()))
            .cloned()
            .collect();
        Ok(ActiveState {
            next_generation: next_generation_floor(max_gen.unwrap_or(0))?,
            active_generation: None,
            legacy_config_pending,
            intent: max_gen.map(|g| LifecycleIntent::Resetting {
                generation: g,
                public_key: primary_key,
                extra_public_keys,
                sweep_generations: gens.to_vec(),
                sweep_identities,
                orphan_only: true,
                sweep_legacy: None,
                active_disk_verified: false,
            }),
            ..ActiveState::default()
        })
    }
}

impl ExpectedResetWipe {
    fn requires_existing_state(&self) -> bool {
        self.active_generation.is_some() || self.operation_id.is_some() || self.expected_intent.is_some()
    }
}

fn verify_expected_wipe_state(state: &ActiveState, expected: &ExpectedResetWipe) -> Result<(), SandboxError> {
    if generation_mismatch(expected.active_generation, state.active_generation) {
        return Err(SandboxError::Config(
            "sandbox generation changed before disk wipe; refresh and retry Reset disk".into(),
        ));
    }
    if let Some(op_id) = expected.operation_id
        && state.active_operation != Some((op_id, OperationKind::ResetDisk))
    {
        return Err(SandboxError::Config(
            "sandbox reset operation reservation changed before disk wipe; refresh and retry Reset disk".into(),
        ));
    }
    if let Some(exp_intent) = &expected.expected_intent
        && state.intent != *exp_intent
    {
        return Err(SandboxError::Config(
            "sandbox reset targets changed before disk wipe; inspect active.json and retry Reset disk".into(),
        ));
    }
    Ok(())
}

fn generation_mismatch(expected: Option<u64>, actual: Option<u64>) -> bool {
    matches!(expected, Some(0) if actual.is_some())
        || matches!(expected, Some(want) if want > 0 && actual != Some(want))
}

fn apply_completed_outcome(state: &mut ActiveState, completed: Option<OperationOutcome>) {
    if let Some(outcome) = completed {
        state.active_operation = None;
        state.next_operation_id = state.next_operation_id.max(outcome.id + 1);
        state.last_operation = Some(outcome);
    }
}

pub use crate::reset_fs::stop_extra_generations;

#[cfg(test)]
pub(crate) use crate::reset_fs::clear_generation_dir;
