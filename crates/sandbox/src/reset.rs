//! Confirmed stopped-generation wiping and orphaned-generation cleanup with
//! atomic operation-outcome persistence in `active.json`.

use crate::SandboxManager;
use crate::instance::{self, ActiveState, LifecycleIntent, OperationOutcome};
use crate::provider::{SandboxError, SandboxStatus};
use crate::{macos_locks, macos_runtime};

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

    /// Same as [`Self::wipe_stopped_generation`], atomically recording `completed`
    /// and clearing `active_operation` in the same `active.json` write as clearing
    /// `intent` so a crash immediately afterward never marks the reset failed.
    pub fn wipe_stopped_generation_with_outcome(
        &self,
        expected_generation: Option<u64>,
        completed: Option<OperationOutcome>,
    ) -> Result<SandboxStatus, SandboxError> {
        let _lock = macos_locks::acquire_instance_lock_in(&self.paths.instance_root())?;
        let Some(mut state) = self.load_state_for_wipe(expected_generation)? else {
            return self.wipe_orphaned_generations(completed);
        };
        if generation_mismatch(expected_generation, state.active_generation) {
            return Err(SandboxError::Config(
                "sandbox generation changed before disk wipe; refresh and retry Reset disk".into(),
            ));
        }
        self.advance_generation_floor(&mut state)?;
        self.remove_reset_targets(&state)?;
        macos_runtime::clear_reset_state(&mut state);
        apply_completed_outcome(&mut state, completed);
        state.save(&self.paths.active_state_file())?;
        Ok(self.status())
    }

    fn load_state_for_wipe(&self, expected_generation: Option<u64>) -> Result<Option<ActiveState>, SandboxError> {
        match self.inspect_active_state() {
            Ok(s) => Ok(Some(s)),
            Err(SandboxError::RecoveryRequired(_)) if !self.paths.active_state_file().exists() => {
                if expected_generation.is_some() {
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
        if let Some(dir) = state.active_dir(&self.paths) {
            macos_runtime::remove_generation_files(&dir, state.legacy_dir.is_some())?;
        }
        if let Some(LifecycleIntent::Resetting { sweep_generations, sweep_legacy, .. }) = &state.intent {
            for &gen_id in sweep_generations {
                macos_runtime::remove_generation_files(&self.paths.generation_dir(gen_id), false)?;
            }
            self.remove_swept_legacy_dir(state, sweep_legacy.as_ref())?;
        }
        Ok(())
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
            macos_runtime::remove_generation_files(&target.dir, true)?;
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
            }),
            ..ActiveState::default()
        })
    }
}

/// Generations besides `active_dir` to stop: while a `Resetting` intent is
/// active, stop only its explicitly confirmed `sweep_generations`; otherwise
/// enumerate every non-active generation directory on disk for an explicit Stop.
pub fn stop_extra_generations(
    state: &ActiveState,
    paths: &crate::config::SandboxPaths,
) -> Result<Vec<u64>, SandboxError> {
    match &state.intent {
        Some(LifecycleIntent::Resetting { sweep_generations, .. }) => Ok(sweep_generations.clone()),
        _ => {
            let active_native = state.legacy_dir.is_none().then_some(state.active_generation).flatten();
            Ok(instance::try_find_existing_generations(&paths.instance_root())?
                .into_iter()
                .filter(|&g| active_native != Some(g))
                .collect())
        }
    }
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

/// Remove all persisted files for `dir` (deleting `gen-<N>` or legacy files).
pub(crate) fn clear_generation_dir(dir: &std::path::Path, is_legacy: bool) -> Result<(), SandboxError> {
    if !is_legacy {
        return remove_native_generation_dir(dir);
    }
    if !crate::migration::ensure_unredirected_legacy_dir(dir)? {
        return Ok(());
    }
    for rel in ["disk.img", "state.json", "identity.json", "vm.sock"] {
        let p = dir.join(rel);
        match std::fs::remove_file(&p) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(SandboxError::Io(format!("remove legacy sandbox file {}: {e}", p.display()))),
        }
    }
    clean_legacy_seed_dir(&dir.join("seed"))?;
    remove_path_if_present(&dir.join("staging"))
}

fn remove_native_generation_dir(dir: &std::path::Path) -> Result<(), SandboxError> {
    let meta = match std::fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(SandboxError::Io(format!("inspect sandbox generation {}: {e}", dir.display()))),
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err(SandboxError::Config(format!(
            "refusing to wipe symlinked or non-directory sandbox generation {}",
            dir.display()
        )));
    }
    std::fs::remove_dir_all(dir)
        .map_err(|e| SandboxError::Io(format!("remove sandbox generation {}: {e}", dir.display())))
}

fn clean_legacy_seed_dir(seed_dir: &std::path::Path) -> Result<(), SandboxError> {
    let meta = match std::fs::symlink_metadata(seed_dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(SandboxError::Io(format!("inspect legacy seed {}: {e}", seed_dir.display()))),
    };
    if meta.file_type().is_symlink() {
        // Unlink the redirected symlink itself without traversing into its target.
        return std::fs::remove_file(seed_dir)
            .map_err(|e| SandboxError::Io(format!("remove legacy seed symlink {}: {e}", seed_dir.display())));
    }
    if meta.file_type().is_dir() {
        let bin = seed_dir.join("yori-linux-aarch64");
        match std::fs::remove_file(&bin) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(SandboxError::Io(format!("remove legacy sandbox file {}: {e}", bin.display()))),
        }
    }
    Ok(())
}

fn remove_path_if_present(path: &std::path::Path) -> Result<(), SandboxError> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(SandboxError::Io(format!("inspect legacy sandbox path {}: {e}", path.display()))),
    };
    let res = if meta.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
    res.map_err(|e| SandboxError::Io(format!("remove legacy sandbox path {}: {e}", path.display())))
}
