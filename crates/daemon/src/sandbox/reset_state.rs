//! Durable reset-intent planning and execution for the daemon sandbox supervisor.

pub(super) use super::op_state::{
    ActionScope, persist_operation_outcome, persist_operation_reservation, resolve_primary_reset_key,
};
pub(super) use super::reset_legacy::{collect_verified_sweep_identities, synthetic_recovery_reset_state};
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

pub(super) struct PlannedReset {
    pub generation: Option<u64>,
    pub legacy_key: Option<yori_net::PublicKey>,
    pub keys: Vec<yori_net::PublicKey>,
    pub state_to_commit: Option<ActiveState>,
    pub sweep_unidentified_sandbox_machines: bool,
    pub preserved_keys: Vec<yori_net::PublicKey>,
    pub preserved_has_unidentified: bool,
}

pub(super) fn plan_reset_intent(mgr: &SandboxManager, scope: ActionScope) -> Result<PlannedReset> {
    scope.validate_for(yori_sandbox::OperationKind::ResetDisk)?;
    let active = match mgr.inspect_active_state() {
        Ok(a) => a,
        Err(yori_sandbox::SandboxError::RecoveryRequired(_)) if !mgr.paths().active_state_file().exists() => {
            return plan_missing_metadata_reset(mgr, scope);
        }
        Err(err) => return Err(anyhow::Error::from(err)),
    };
    if !reset_generation_matches(&active, scope.expected_generation) {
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
    build_planned_reset(mgr, active, scope.all_generations, is_orphan_sweep)
}

fn build_planned_reset(
    mgr: &SandboxManager,
    active: ActiveState,
    all_generations: bool,
    is_orphan_sweep: bool,
) -> Result<PlannedReset> {
    let generation = active.active_generation;
    let is_legacy = active.legacy_dir.is_some();
    let active_native_gen = (!is_legacy).then_some(generation).flatten();
    let primary_str = resolve_primary_reset_key(&active, mgr.paths())?;
    let legacy_sweep = super::reset_legacy::plan_non_active_legacy_sweep(mgr, &active, all_generations)?;
    let (mut extra_public_keys, sweep_generations) =
        resolve_reset_sweep(mgr, &active, all_generations, is_orphan_sweep, primary_str.as_deref())?;
    merge_legacy_reset_key(&mut extra_public_keys, primary_str.as_deref(), legacy_sweep.legacy_key.as_deref());
    let legacy_key = is_legacy
        .then_some(primary_str.as_deref())
        .flatten()
        .or(legacy_sweep.legacy_key.as_deref())
        .and_then(|k| yori_sandbox::parse_public_key(k).ok());
    let sweep_identities = collect_verified_sweep_identities(mgr, &sweep_generations)?;
    let (mut preserved_keys, mut preserved_has_unidentified) =
        preserved_generations_scope(mgr, active_native_gen, &sweep_generations)?;
    super::reset_legacy::append_preserved_legacy_scope(
        mgr,
        &active,
        legacy_sweep.sweep_legacy.is_some(),
        &mut preserved_keys,
        &mut preserved_has_unidentified,
    );
    let unidentified = has_unidentified_reset_target(
        generation,
        primary_str.as_deref(),
        legacy_sweep.unidentified,
        &sweep_generations,
        &sweep_identities,
    );
    let active_disk_verified = matches!(active.load_identity(mgr.paths()), yori_sandbox::IdentityLoad::Valid(_));
    let state_to_commit = build_reset_commit_state(
        active,
        &primary_str,
        &extra_public_keys,
        (sweep_generations, sweep_identities),
        (legacy_sweep.sweep_legacy, active_disk_verified),
    );
    let keys = dedup_parsed_keys(primary_str.into_iter().chain(extra_public_keys));
    Ok(PlannedReset {
        generation,
        legacy_key,
        keys,
        state_to_commit,
        sweep_unidentified_sandbox_machines: unidentified,
        preserved_keys,
        preserved_has_unidentified,
    })
}

fn build_reset_commit_state(
    mut active: ActiveState,
    primary_str: &Option<String>,
    extra_public_keys: &[String],
    sweep: (Vec<u64>, Vec<(u64, String)>),
    legacy_and_disk: (Option<yori_sandbox::SweptLegacyTarget>, bool),
) -> Option<ActiveState> {
    let (sweep_legacy, active_disk_verified) = legacy_and_disk;
    let generation = active.active_generation;
    let commit_gen = generation.or_else(|| sweep.0.last().copied()).or(sweep_legacy.is_some().then_some(0))?;
    active.intent = Some(LifecycleIntent::Resetting {
        generation: commit_gen,
        public_key: primary_str.clone(),
        extra_public_keys: extra_public_keys.to_vec(),
        sweep_generations: sweep.0,
        sweep_identities: sweep.1,
        orphan_only: generation.is_none(),
        sweep_legacy,
        active_disk_verified,
    });
    Some(active)
}

fn merge_legacy_reset_key(extra: &mut Vec<String>, primary: Option<&str>, legacy: Option<&str>) {
    if let Some(lk) = legacy
        && primary != Some(lk)
        && !extra.iter().any(|k| k == lk)
    {
        extra.push(lk.to_string());
    }
}

fn has_unidentified_reset_target(
    generation: Option<u64>,
    primary: Option<&str>,
    legacy_unidentified: bool,
    sweep_generations: &[u64],
    sweep_identities: &[(u64, String)],
) -> bool {
    (generation.is_some() && primary.is_none())
        || legacy_unidentified
        || sweep_generations.iter().any(|&g| !sweep_identities.iter().any(|(id, _)| *id == g))
}

fn preserved_generations_scope(
    mgr: &SandboxManager,
    active_gen: Option<u64>,
    sweep_gens: &[u64],
) -> Result<(Vec<yori_net::PublicKey>, bool)> {
    let all = yori_sandbox::instance::try_find_existing_generations(&mgr.paths().instance_root())?;
    let (mut keys, mut has_unidentified) = (Vec::new(), false);
    for g in all {
        if active_gen == Some(g) || sweep_gens.contains(&g) {
            continue;
        }
        match mgr.generation_public_key(g).and_then(|s| yori_sandbox::parse_public_key(&s).ok()) {
            Some(key) if !keys.contains(&key) => keys.push(key),
            Some(_) => {}
            None => has_unidentified = true,
        }
    }
    Ok((keys, has_unidentified))
}

fn plan_missing_metadata_reset(mgr: &SandboxManager, scope: ActionScope) -> Result<PlannedReset> {
    if !mgr.is_supported() {
        bail!("sandbox operation is not supported on this host");
    }
    if scope.expected_generation.is_some_and(|want| want != 0) {
        bail!("sandbox generation changed; refresh and retry Reset disk");
    }
    let synthetic = synthetic_recovery_reset_state(mgr)?;
    if !scope.all_generations && synthetic.intent.is_some() {
        bail!(
            "sandbox metadata (active.json) is missing while orphaned sandbox data exists on disk; pass --all-generations to wipe every generation"
        );
    }
    let (keys, unidentified) = missing_metadata_reset_keys(mgr, &synthetic);
    let generation = synthetic.active_generation;
    let is_legacy = synthetic.legacy_dir.is_some();
    let legacy_key = is_legacy
        .then(|| match &synthetic.intent {
            Some(LifecycleIntent::Resetting { public_key: Some(k), .. }) => yori_sandbox::parse_public_key(k).ok(),
            _ => None,
        })
        .flatten();
    let state_to_commit = synthetic.intent.is_some().then_some(synthetic);
    Ok(PlannedReset {
        generation,
        legacy_key,
        keys,
        state_to_commit,
        sweep_unidentified_sandbox_machines: unidentified,
        preserved_keys: Vec::new(),
        preserved_has_unidentified: false,
    })
}

fn missing_metadata_reset_keys(mgr: &SandboxManager, synthetic: &ActiveState) -> (Vec<yori_net::PublicKey>, bool) {
    let Some(LifecycleIntent::Resetting { public_key, extra_public_keys, sweep_generations, .. }) = &synthetic.intent
    else {
        return (Vec::new(), false);
    };
    let unidentified = (synthetic.legacy_dir.is_some() && public_key.is_none())
        || sweep_generations.iter().any(|&g| mgr.generation_public_key(g).is_none());
    let keys = dedup_parsed_keys(public_key.iter().chain(extra_public_keys.iter()).cloned());
    (keys, unidentified)
}

fn resolve_reset_sweep(
    mgr: &SandboxManager,
    active: &ActiveState,
    all_generations: bool,
    is_orphan_sweep: bool,
    primary: Option<&str>,
) -> Result<(Vec<String>, Vec<u64>)> {
    if all_generations {
        let all = yori_sandbox::instance::try_find_existing_generations(&mgr.paths().instance_root())?;
        let active_native = active.legacy_dir.is_none().then_some(active.active_generation).flatten();
        let orphans: Vec<u64> = all.into_iter().filter(|&g| active_native != Some(g)).collect();
        return Ok((
            collect_extra_reset_keys(mgr, active, &orphans, primary),
            merge_sweep_generations(active, &orphans),
        ));
    }
    if active.active_generation.is_none() {
        ensure_no_unconfirmed_orphans(mgr, active, is_orphan_sweep)?;
    }
    Ok((Vec::new(), Vec::new()))
}

fn ensure_no_unconfirmed_orphans(mgr: &SandboxManager, active: &ActiveState, is_orphan_sweep: bool) -> Result<()> {
    let mut pending = yori_sandbox::instance::try_find_existing_generations(&mgr.paths().instance_root())?;
    if is_orphan_sweep && let Some(LifecycleIntent::Resetting { sweep_generations, .. }) = &active.intent {
        for &g in sweep_generations {
            if !pending.contains(&g) {
                pending.push(g);
            }
        }
        pending.sort_unstable();
    }
    if !pending.is_empty()
        || is_orphan_sweep
        || super::reset_legacy::detect_non_active_legacy_for_reset(mgr, active)?.is_some()
    {
        bail!(
            "orphaned sandbox generation(s) {:?} exist outside active metadata; pass --all-generations to wipe every generation",
            pending
        );
    }
    Ok(())
}

impl Daemon {
    /// Validate reset generation + check conflicting host grants before
    /// persisting any `ResetDisk` reservation or destructive `Resetting` intent.
    pub(super) async fn preflight_reset_for_reservation(
        &self,
        mgr: &Arc<SandboxManager>,
        scope: ActionScope,
    ) -> Result<()> {
        let m = mgr.clone();
        let mut plan = tokio::task::spawn_blocking(move || plan_reset_intent(&m, scope)).await??;
        self.augment_reset_plan_with_sandbox_machines(&mut plan).await?;
        self.ensure_no_host_grants_for_reset(&plan.keys).await
    }

    pub(super) async fn do_sandbox_reset(&self, op_id: u64, scope: ActionScope) -> Result<()> {
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        if !mgr.is_supported() {
            bail!("sandbox reset is not supported on this host");
        }
        let mut plan = plan_reset_intent(&mgr, scope)?;
        self.augment_reset_plan_with_sandbox_machines(&mut plan).await?;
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
            self.forget_sandbox_machine(key, plan.legacy_key == Some(key)).await?;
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
            if d.sandbox.is_sealed() {
                bail!("the daemon is restarting; try again in a moment");
            }
            let lock = wipe_mgr.acquire_instance_lock().map_err(anyhow::Error::from)?;
            d.sandbox.commit_disk_if_unsealed(|| {
                wipe_mgr.wipe_stopped_generation_locked(&lock, expected, outcome).map_err(anyhow::Error::from)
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
