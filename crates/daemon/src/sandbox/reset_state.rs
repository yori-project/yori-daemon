//! Durable reset-intent recording, generation expectation checks, and
//! operation-outcome persistence for the daemon sandbox supervisor.

use super::trust::persisted_key;
use crate::Daemon;
use anyhow::{Result, bail};
use std::sync::Arc;
use yori_sandbox::{ActiveState, LifecycleIntent, OperationOutcome, SandboxManager};

/// Check whether `active` satisfies an optional client `expected_generation`.
/// `None` is unconditional (older clients); `Some(0)` expects no active
/// generation (or an active missing-metadata orphan sweep); `Some(n)` (`n >= 1`)
/// requires `active.active_generation == Some(n)`.
pub(super) fn reset_generation_matches(active: &ActiveState, expected: Option<u64>) -> bool {
    match expected {
        None => true,
        Some(0) => active.active_generation.is_none(),
        Some(want) => active.active_generation == Some(want),
    }
}

pub(super) fn load_active_for_operation(
    mgr: &SandboxManager,
    kind: yori_sandbox::OperationKind,
    expected_generation: Option<u64>,
) -> Result<ActiveState> {
    match mgr.inspect_active_state() {
        Ok(a) => Ok(a),
        Err(yori_sandbox::SandboxError::RecoveryRequired(_))
            if matches!(kind, yori_sandbox::OperationKind::ResetDisk | yori_sandbox::OperationKind::Stop)
                && !mgr.paths().active_state_file().exists() =>
        {
            if !mgr.is_supported() {
                bail!("sandbox operation is not supported on this host");
            }
            if expected_generation.is_some_and(|want| want != 0) {
                bail!("sandbox generation changed; refresh and retry");
            }
            if kind == yori_sandbox::OperationKind::Stop {
                // Keep active_generation = None, next_generation = 1 so orphan
                // RecoveryRequired stays enforced while durably recording Stop.
                Ok(ActiveState::default())
            } else {
                synthetic_recovery_reset_state(mgr)
            }
        }
        Err(err) => Err(anyhow::Error::from(err)),
    }
}

pub(super) fn synthetic_recovery_reset_state(mgr: &SandboxManager) -> Result<ActiveState> {
    let gens = yori_sandbox::instance::try_find_existing_generations(&mgr.paths().instance_root())?;
    let max_gen = gens.last().copied().unwrap_or(0);
    let primary_key = gens.last().copied().and_then(|g| mgr.generation_public_key(g));
    let extra_public_keys: Vec<String> =
        mgr.orphaned_generation_keys().into_iter().filter(|k| primary_key.as_deref() != Some(k.as_str())).collect();
    Ok(ActiveState {
        next_generation: max_gen.saturating_add(1).max(1),
        active_generation: None,
        intent: gens.last().copied().map(|g| LifecycleIntent::Resetting {
            generation: g,
            public_key: primary_key,
            extra_public_keys,
            sweep_generations: gens,
            orphan_only: true,
        }),
        enrolled_public_key: None,
        ..ActiveState::default()
    })
}

pub(super) async fn persist_operation_outcome(
    mgr: &Arc<SandboxManager>,
    me: std::sync::Weak<Daemon>,
    outcome: OperationOutcome,
) -> Result<()> {
    let m = mgr.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let Some(d) = me.upgrade() else {
            return Ok(());
        };
        if d.sandbox.is_sealed() {
            return Ok(());
        }
        let mut active = match m.inspect_active_state() {
            Ok(a) => a,
            Err(yori_sandbox::SandboxError::RecoveryRequired(_))
                if outcome.action == yori_sandbox::OperationKind::Stop && !m.paths().active_state_file().exists() =>
            {
                return Ok(());
            }
            Err(err) => return Err(anyhow::Error::from(err)),
        };
        active.active_operation = None;
        active.last_operation = Some(outcome);
        d.sandbox.commit_disk_if_unsealed(|| m.save_active_state(&active).map_err(anyhow::Error::from))
    })
    .await
    .map_err(anyhow::Error::from)
    .and_then(|r| r)
}

pub(super) async fn persist_operation_reservation(
    mgr: &Arc<SandboxManager>,
    me: std::sync::Weak<Daemon>,
    op_id: u64,
    kind: yori_sandbox::OperationKind,
    expected_generation: Option<u64>,
) -> Result<ActiveState> {
    let m = mgr.clone();
    tokio::task::spawn_blocking(move || -> Result<ActiveState> {
        let Some(d) = me.upgrade() else {
            return Err(anyhow::anyhow!("the daemon is restarting; try again in a moment"));
        };
        if d.sandbox.is_sealed() {
            return Err(anyhow::anyhow!("the daemon is restarting; try again in a moment"));
        }
        // For ResetDisk, persist the newly confirmed Resetting scope atomically
        // with the operation reservation so crash recovery can never execute an
        // older, broader intent left by a previous failed reset.
        let mut active = if kind == yori_sandbox::OperationKind::ResetDisk {
            let plan = plan_reset_intent(&m, expected_generation)?;
            match plan.state_to_commit {
                Some(state) => state,
                None => load_active_for_operation(&m, kind, expected_generation)?,
            }
        } else {
            let loaded = load_active_for_operation(&m, kind, expected_generation)?;
            if !reset_generation_matches(&loaded, expected_generation) {
                bail!("sandbox generation changed; refresh and retry");
            }
            loaded
        };
        active.next_operation_id = active.next_operation_id.max(op_id + 1);
        active.active_operation = Some((op_id, kind));
        save_reservation_checked(&d, &m, &active, op_id, kind)?;
        Ok(active)
    })
    .await
    .map_err(anyhow::Error::from)
    .and_then(|r| r)
}

fn save_reservation_checked(
    d: &Daemon,
    m: &SandboxManager,
    active: &ActiveState,
    op_id: u64,
    kind: yori_sandbox::OperationKind,
) -> Result<()> {
    let path = m.paths().active_state_file();
    let prev = std::fs::read(&path).ok();
    let Err(err) = d.sandbox.commit_disk_if_unsealed(|| m.save_active_state(active).map_err(anyhow::Error::from))
    else {
        return Ok(());
    };
    let has_op = || matches!(ActiveState::load(&path), Ok(Some(s)) if s.active_operation == Some((op_id, kind)));
    if !has_op() {
        return Err(err);
    }
    let _ = d.sandbox.commit_disk_if_unsealed(|| rollback_active_file(&path, prev.as_deref()));
    if has_op() {
        crate::log::log!(d.config.log, "yori: sandbox reservation published despite sync error: {err:#}");
        return Ok(());
    }
    Err(err)
}

fn rollback_active_file(path: &std::path::Path, prev: Option<&[u8]>) -> Result<()> {
    let Some(bytes) = prev else {
        return match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        };
    };
    let tmp = path.with_extension(format!("rollback.{}.tmp", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.into()
    })
}

pub(super) struct PlannedReset {
    pub generation: Option<u64>,
    pub is_legacy: bool,
    pub keys: Vec<yori_net::PublicKey>,
    pub state_to_commit: Option<ActiveState>,
}

pub(super) fn plan_reset_intent(mgr: &SandboxManager, expected_generation: Option<u64>) -> Result<PlannedReset> {
    let mut active = match mgr.inspect_active_state() {
        Ok(a) => a,
        Err(yori_sandbox::SandboxError::RecoveryRequired(_)) if !mgr.paths().active_state_file().exists() => {
            return plan_missing_metadata_reset(mgr, expected_generation);
        }
        Err(err) => return Err(anyhow::Error::from(err)),
    };
    if !reset_generation_matches(&active, expected_generation) {
        bail!("sandbox generation changed; refresh and retry Reset disk");
    }
    if !mgr.is_supported() {
        bail!("sandbox reset is not supported on this host");
    }
    let is_orphan_sweep = matches!(&active.intent, Some(LifecycleIntent::Resetting { orphan_only: true, .. }));
    if is_orphan_sweep && active.active_generation.is_some() {
        bail!(
            "conflicting sandbox recovery metadata (orphan reset intent alongside active generation {:?}); inspect active.json before resetting",
            active.active_generation
        );
    }
    let generation = active.active_generation;
    let is_legacy = active.legacy_dir.is_some();
    let primary_str = resolve_primary_reset_key(&active, mgr.paths());
    let sweep_unscoped = is_orphan_sweep || generation.is_none() || expected_generation.is_none();
    let (extra_public_keys, sweep_generations) =
        resolve_reset_sweep(mgr, &active, sweep_unscoped, primary_str.as_deref())?;
    let state_to_commit = generation.or_else(|| sweep_generations.last().copied()).map(|gen_id| {
        active.intent = Some(LifecycleIntent::Resetting {
            generation: gen_id,
            public_key: primary_str.clone(),
            extra_public_keys: extra_public_keys.clone(),
            sweep_generations,
            orphan_only: generation.is_none(),
        });
        active
    });
    let keys = dedup_parsed_keys(primary_str.into_iter().chain(extra_public_keys));
    Ok(PlannedReset { generation, is_legacy, keys, state_to_commit })
}

fn plan_missing_metadata_reset(mgr: &SandboxManager, expected_generation: Option<u64>) -> Result<PlannedReset> {
    if !mgr.is_supported() {
        bail!("sandbox operation is not supported on this host");
    }
    if expected_generation.is_some_and(|want| want != 0) {
        bail!("sandbox generation changed; refresh and retry Reset disk");
    }
    let synthetic = synthetic_recovery_reset_state(mgr)?;
    let keys = dedup_parsed_keys(mgr.orphaned_generation_keys());
    let state_to_commit = synthetic.intent.is_some().then_some(synthetic);
    Ok(PlannedReset { generation: None, is_legacy: false, keys, state_to_commit })
}

fn resolve_primary_reset_key(active: &ActiveState, paths: &yori_sandbox::SandboxPaths) -> Option<String> {
    persisted_key(active, paths)
        .ok()
        .flatten()
        .or_else(|| active.enrolled_public_key.as_deref().and_then(|k| yori_sandbox::parse_public_key(k).ok()))
        .map(|k| k.to_string())
}

fn resolve_reset_sweep(
    mgr: &SandboxManager,
    active: &ActiveState,
    sweep_unscoped: bool,
    primary: Option<&str>,
) -> Result<(Vec<String>, Vec<u64>)> {
    if !sweep_unscoped {
        return Ok((Vec::new(), Vec::new()));
    }
    let orphans = yori_sandbox::instance::try_stale_orphan_generations(active, mgr.paths())?;
    Ok((collect_extra_reset_keys(mgr, active, &orphans, primary), merge_sweep_generations(active, &orphans)))
}

impl Daemon {
    /// Validate reset generation + check conflicting host grants before
    /// persisting any `ResetDisk` reservation or destructive `Resetting` intent.
    pub(super) async fn preflight_reset_for_reservation(
        &self,
        mgr: &Arc<SandboxManager>,
        expected_generation: Option<u64>,
    ) -> Result<()> {
        let m = mgr.clone();
        let plan = tokio::task::spawn_blocking(move || plan_reset_intent(&m, expected_generation)).await??;
        self.ensure_no_host_grants_for_reset(&plan.keys).await
    }

    pub(super) async fn do_sandbox_reset(&self, op_id: u64, expected_generation: Option<u64>) -> Result<()> {
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        if !mgr.is_supported() {
            bail!("sandbox reset is not supported on this host");
        }
        let plan = plan_reset_intent(&mgr, expected_generation)?;
        self.ensure_no_host_grants_for_reset(&plan.keys).await?;
        let cfg_guard = self.sandbox.config_lock.lock().await;
        self.sandbox.commit_disk_if_unsealed(|| commit_reset_intent(&mgr, &plan))?;
        drop(cfg_guard);
        self.set_sandbox_progress(yori_sandbox::SandboxProgress::with_stage(
            yori_sandbox::ProgressStage::Resetting,
            "Resetting sandbox disk…",
        ));
        let stop_mgr = mgr.clone();
        tokio::task::spawn_blocking(move || stop_mgr.stop()).await??;
        for key in plan.keys {
            self.forget_sandbox_machine(key, plan.is_legacy).await?;
        }
        let save_err = self.patch_sandbox_enabled(&mgr, false).await.err();
        let outcome = reset_completed_outcome(op_id, save_err.as_ref());
        self.wipe_generation_serialized(&mgr, Some(plan.generation.unwrap_or(0)), Some(outcome)).await?;
        let mut s = self.sandbox.state.lock().unwrap();
        (s.authenticated, s.auth_failure, s.auth_failed_endpoint) = (None, None, None);
        s.lifecycle_rev += 1;
        drop(s);
        if let Some(err) = save_err {
            bail!("sandbox disk reset, but saving enabled=false failed: {err:#}");
        }
        Ok(())
    }

    pub(super) async fn wipe_generation_serialized(
        &self,
        mgr: &Arc<SandboxManager>,
        expected: Option<u64>,
        outcome: Option<OperationOutcome>,
    ) -> Result<()> {
        let _cfg_guard = self.sandbox.config_lock.lock().await;
        let (wipe_mgr, me) = (mgr.clone(), self.me.clone());
        tokio::task::spawn_blocking(move || {
            let d = me.upgrade().ok_or_else(|| anyhow::anyhow!("the daemon is restarting; try again in a moment"))?;
            d.sandbox.commit_disk_if_unsealed(|| {
                wipe_mgr.wipe_stopped_generation_with_outcome(expected, outcome).map_err(anyhow::Error::from)
            })
        })
        .await??;
        Ok(())
    }
}

pub(super) fn reset_completed_outcome(op_id: u64, save_err: Option<&anyhow::Error>) -> OperationOutcome {
    OperationOutcome {
        id: op_id,
        action: yori_sandbox::OperationKind::ResetDisk,
        ok: save_err.is_none(),
        error: save_err.map(|e| format!("sandbox disk reset, but saving enabled=false failed: {e:#}")),
    }
}

pub(super) fn commit_reset_intent(mgr: &SandboxManager, plan: &PlannedReset) -> Result<()> {
    if let Some(state) = &plan.state_to_commit {
        mgr.save_active_state(state).map_err(anyhow::Error::from)?;
    }
    Ok(())
}

fn merge_sweep_generations(active: &ActiveState, orphans: &[u64]) -> Vec<u64> {
    let mut set = std::collections::BTreeSet::new();
    if let Some(LifecycleIntent::Resetting { sweep_generations, .. }) = &active.intent {
        set.extend(sweep_generations.iter().copied());
    }
    set.extend(orphans.iter().copied());
    set.into_iter().collect()
}

fn collect_extra_reset_keys(
    mgr: &SandboxManager,
    active: &ActiveState,
    orphans: &[u64],
    primary: Option<&str>,
) -> Vec<String> {
    let mut extra_set = std::collections::BTreeSet::new();
    if let Some(LifecycleIntent::Resetting { public_key, extra_public_keys, .. }) = &active.intent {
        extra_set.extend(public_key.iter().chain(extra_public_keys.iter()).cloned());
    }
    for &gen_id in orphans {
        if let Some(key) = mgr.generation_public_key(gen_id) {
            extra_set.insert(key);
        }
    }
    if let Some(p) = primary {
        extra_set.remove(p);
    }
    extra_set.into_iter().collect()
}

fn dedup_parsed_keys(keys: impl IntoIterator<Item = String>) -> Vec<yori_net::PublicKey> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for k in keys {
        if seen.insert(k.clone())
            && let Ok(parsed) = yori_sandbox::parse_public_key(&k)
        {
            out.push(parsed);
        }
    }
    out
}
