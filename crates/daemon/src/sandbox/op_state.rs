//! Durable operation reservation and outcome persistence for sandbox lifecycle RPCs.

use super::reset_state::{plan_reset_intent, reset_generation_matches, synthetic_recovery_reset_state};
use crate::Daemon;
use anyhow::{Result, bail};
use std::sync::Arc;
use yori_sandbox::{ActiveState, OperationKind, OperationOutcome, SandboxManager};

/// Generation binding and explicit multi-generation consent for a lifecycle action.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ActionScope {
    pub expected_generation: Option<u64>,
    pub all_generations: bool,
}

impl ActionScope {
    #[cfg(test)]
    pub(super) const fn for_generation(expected_generation: Option<u64>) -> Self {
        Self { expected_generation, all_generations: false }
    }

    #[cfg(test)]
    pub(super) const fn all_generations() -> Self {
        Self { expected_generation: None, all_generations: true }
    }

    pub(super) fn validate_for(self, kind: OperationKind) -> Result<()> {
        if self.all_generations && kind != OperationKind::ResetDisk {
            bail!("--all-generations is only valid for ResetDisk");
        }
        if self.all_generations && self.expected_generation.is_some() {
            bail!("--all-generations cannot be combined with expected_generation");
        }
        Ok(())
    }
}

pub(super) fn load_active_for_operation(
    mgr: &SandboxManager,
    kind: OperationKind,
    scope: ActionScope,
) -> Result<ActiveState> {
    match mgr.inspect_active_state() {
        Ok(a) => Ok(a),
        Err(yori_sandbox::SandboxError::RecoveryRequired(_) | yori_sandbox::SandboxError::Config(_))
            if kind == OperationKind::Stop =>
        {
            load_missing_metadata_active(mgr, kind, scope)
        }
        Err(yori_sandbox::SandboxError::RecoveryRequired(_))
            if kind == OperationKind::ResetDisk && !mgr.paths().active_state_file().exists() =>
        {
            load_missing_metadata_active(mgr, kind, scope)
        }
        Err(err) => Err(anyhow::Error::from(err)),
    }
}

fn load_missing_metadata_active(mgr: &SandboxManager, kind: OperationKind, scope: ActionScope) -> Result<ActiveState> {
    if !mgr.is_supported() {
        bail!("sandbox operation is not supported on this host");
    }
    if scope.expected_generation.is_some_and(|want| want != 0) {
        bail!("sandbox generation changed; refresh and retry");
    }
    if kind == OperationKind::Stop {
        // Validate any coexisting legacy dir without creating active.json.
        let _ = yori_sandbox::instance::detect_legacy_instance_with_lock(mgr.paths())?;
        return Ok(ActiveState::default());
    }
    let synthetic = synthetic_recovery_reset_state(mgr)?;
    if !scope.all_generations && synthetic.intent.is_some() {
        bail!(
            "sandbox metadata (active.json) is missing while orphaned generations exist on disk; pass --all-generations to wipe every generation"
        );
    }
    Ok(synthetic)
}

/// Outcome of attempting to durably commit a completed operation to `active.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OutcomePersist {
    Committed,
    Superseded,
}

pub(super) async fn persist_operation_outcome(
    mgr: &Arc<SandboxManager>,
    me: std::sync::Weak<Daemon>,
    outcome: OperationOutcome,
) -> Result<OutcomePersist> {
    let m = mgr.clone();
    tokio::task::spawn_blocking(move || -> Result<OutcomePersist> {
        let Some(d) = me.upgrade().filter(|d| !d.sandbox.is_sealed()) else {
            return Ok(OutcomePersist::Committed);
        };
        let mut active = match m.inspect_active_state() {
            Ok(a) => a,
            Err(yori_sandbox::SandboxError::RecoveryRequired(_) | yori_sandbox::SandboxError::Config(_))
                if outcome.action == yori_sandbox::OperationKind::Stop =>
            {
                return Ok(OutcomePersist::Committed);
            }
            Err(err) => return Err(anyhow::Error::from(err)),
        };
        if !super::reset_state::can_commit_operation_outcome(&active, &outcome) {
            return Ok(OutcomePersist::Superseded);
        }
        active.active_operation = None;
        active.last_operation = Some(outcome);
        d.sandbox.commit_disk_if_unsealed(|| m.save_active_state(&active).map_err(anyhow::Error::from))?;
        Ok(OutcomePersist::Committed)
    })
    .await
    .map_err(anyhow::Error::from)
    .and_then(|r| r)
}

pub(super) async fn persist_operation_reservation(
    mgr: &Arc<SandboxManager>,
    me: std::sync::Weak<Daemon>,
    min_op_id: u64,
    kind: OperationKind,
    scope: ActionScope,
) -> Result<(u64, ActiveState)> {
    let daemon = upgrade_unsealed_daemon(&me)?;
    let planned_reset = plan_reset_state_for_reservation(&daemon, mgr, kind, scope).await?;
    let m = mgr.clone();
    tokio::task::spawn_blocking(move || -> Result<(u64, ActiveState)> {
        if daemon.sandbox.is_sealed() {
            bail!("the daemon is restarting; try again in a moment");
        }
        let (mut active, persist_to_disk) = resolve_reservation_active(&m, planned_reset, kind, scope)?;
        let durable_floor = active
            .next_operation_id
            .max(active.last_operation.as_ref().map_or(0, |o| o.id.saturating_add(1)))
            .max(active.active_operation.map_or(0, |(id, _)| id.saturating_add(1)));
        let op_id = min_op_id.max(durable_floor).max(1);
        if op_id == u64::MAX {
            bail!("sandbox operation counter is exhausted; run Reset disk to recover");
        }
        active.next_operation_id = active.next_operation_id.max(op_id + 1);
        active.active_operation = Some((op_id, kind));
        if persist_to_disk {
            save_reservation_checked(&daemon, &m, &active, op_id, kind)?;
        }
        Ok((op_id, active))
    })
    .await
    .map_err(anyhow::Error::from)
    .and_then(|r| r)
}

fn upgrade_unsealed_daemon(me: &std::sync::Weak<Daemon>) -> Result<Arc<Daemon>> {
    let Some(daemon) = me.upgrade().filter(|d| !d.sandbox.is_sealed()) else {
        bail!("the daemon is restarting; try again in a moment");
    };
    Ok(daemon)
}

async fn plan_reset_state_for_reservation(
    daemon: &Daemon,
    mgr: &Arc<SandboxManager>,
    kind: OperationKind,
    scope: ActionScope,
) -> Result<Option<ActiveState>> {
    if kind != OperationKind::ResetDisk {
        return Ok(None);
    }
    let m = mgr.clone();
    let mut plan = tokio::task::spawn_blocking(move || plan_reset_intent(&m, scope)).await??;
    daemon.augment_reset_plan_with_sandbox_machines(&mut plan).await?;
    Ok(plan.state_to_commit)
}

fn resolve_reservation_active(
    m: &SandboxManager,
    planned_reset: Option<ActiveState>,
    kind: OperationKind,
    scope: ActionScope,
) -> Result<(ActiveState, bool)> {
    if let Some(state) = planned_reset {
        return Ok((state, true));
    }
    let recovery_stop = kind == OperationKind::Stop
        && matches!(
            m.inspect_active_state(),
            Err(yori_sandbox::SandboxError::RecoveryRequired(_) | yori_sandbox::SandboxError::Config(_))
        );
    let loaded = load_active_for_operation(m, kind, scope)?;
    if !reset_generation_matches(&loaded, scope.expected_generation) {
        bail!("sandbox generation changed; refresh and retry");
    }
    Ok((loaded, !recovery_stop))
}

fn save_reservation_checked(
    d: &Daemon,
    m: &SandboxManager,
    active: &ActiveState,
    op_id: u64,
    kind: yori_sandbox::OperationKind,
) -> Result<()> {
    let path = m.paths().active_state_file();
    let prev = match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => bail!("read {} before reservation: {e}", path.display()),
    };
    let Err(err) = d.sandbox.commit_disk_if_unsealed(|| m.save_active_state(active).map_err(anyhow::Error::from))
    else {
        return Ok(());
    };
    let has_op = || matches!(ActiveState::load(&path), Ok(Some(s)) if s.active_operation == Some((op_id, kind)));
    if !has_op() {
        return Err(err);
    }
    let rollback = d.sandbox.commit_disk_if_unsealed(|| {
        yori_sandbox::paths::rollback_active_state_file(&path, prev.as_deref()).map_err(anyhow::Error::from)
    });
    if has_op() {
        crate::log::log!(d.config.log, "yori: sandbox reservation published despite sync error: {err:#}");
        return Ok(());
    }
    if let Err(rb_err) = rollback {
        let why = format!("failed to durably roll back sandbox reservation: {rb_err:#}");
        crate::log::log!(d.config.log, "yori: {why}");
        d.sandbox.state.lock().unwrap().persist_failure = Some(why);
        d.sandbox.tell();
    }
    Err(err)
}

/// Verify an interrupted `LifecycleIntent::Resetting` against persisted generation/identity evidence.
pub(super) fn validate_reset_recovery_target(mgr: &SandboxManager, active: &ActiveState) -> Result<bool> {
    let Some(yori_sandbox::LifecycleIntent::Resetting {
        generation,
        public_key,
        extra_public_keys,
        sweep_generations,
        sweep_identities,
        orphan_only,
        sweep_legacy,
        active_disk_verified,
        active_target,
    }) = &active.intent
    else {
        bail!("missing sandbox reset intent during recovery");
    };
    let active_matches = super::reset_legacy::check_reset_recovery_scope(active, *orphan_only, *generation)?;
    if active_matches {
        super::reset_legacy::verify_active_reset_target(mgr, active, *generation, active_target.as_ref())?;
        verify_active_reset_identity(mgr, active, *generation, public_key.as_deref(), *active_disk_verified)?;
    }
    let orphan_primary = (*orphan_only && *generation > 0).then_some((*generation, public_key.as_deref()));
    verify_sweep_reset_identities(mgr, orphan_primary, extra_public_keys, sweep_generations, sweep_identities)?;
    super::reset_legacy::verify_legacy_sweep_identity(mgr, active, sweep_legacy.as_ref())?;
    Ok(active_matches)
}

fn load_active_disk_identity_for_reset(
    active: &ActiveState,
    dir: &std::path::Path,
) -> Result<Option<yori_sandbox::PersistedSandboxIdentity>> {
    let loaded = if active.legacy_dir.is_some() {
        yori_sandbox::identity::load_legacy_dir_identity_for_reset(dir)
    } else {
        yori_sandbox::identity::load_persisted_identity_at(&dir.join("identity.json"))
    };
    match loaded {
        yori_sandbox::IdentityLoad::Valid(id) => Ok(Some(id)),
        yori_sandbox::IdentityLoad::Corrupt(why) if why.contains("disagrees") => {
            bail!("{why}; inspect legacy identity files before resetting");
        }
        yori_sandbox::IdentityLoad::Missing | yori_sandbox::IdentityLoad::Corrupt(_) => Ok(None),
    }
}

fn verify_active_reset_identity(
    mgr: &SandboxManager,
    active: &ActiveState,
    generation: u64,
    intent_key: Option<&str>,
    active_disk_verified: bool,
) -> Result<()> {
    if let Some(enrolled) = active.enrolled_public_key.as_deref()
        && intent_key != Some(enrolled)
    {
        bail!(
            "sandbox reset intent identity does not match enrolled active state; inspect active.json and run Reset disk again"
        );
    }
    let Some(dir) = active.active_dir(mgr.paths()) else { return Ok(()) };
    let Some(id) = load_active_disk_identity_for_reset(active, &dir)? else {
        if active_disk_verified && intent_key.is_some() && generation_has_disk_data(&dir) {
            bail!(
                "sandbox disk identity for generation {generation} is missing or unreadable while disk data still exists; inspect active.json and run Reset disk again"
            );
        }
        return Ok(());
    };
    if active.legacy_dir.is_none() && id.generation != generation {
        bail!(
            "sandbox disk identity generation does not match interrupted reset intent; inspect active.json and run Reset disk again"
        );
    }
    if intent_key != Some(id.public_key.as_str()) {
        bail!(
            "sandbox disk identity key does not match interrupted reset intent; inspect active.json and run Reset disk again"
        );
    }
    Ok(())
}

/// Resolve primary reset key; fail closed on conflicting legacy or disk identities.
pub(super) fn resolve_primary_reset_key(
    active: &ActiveState,
    paths: &yori_sandbox::SandboxPaths,
) -> Result<Option<String>> {
    let enrolled = active
        .enrolled_public_key
        .as_deref()
        .and_then(|k| yori_sandbox::parse_public_key(k).ok())
        .map(|k| k.to_string());
    let Some(dir) = active.active_dir(paths) else { return Ok(enrolled) };
    let Some(id) = load_active_disk_identity_for_reset(active, &dir)? else { return Ok(enrolled) };
    if active.legacy_dir.is_none() && active.active_generation.is_some_and(|g| id.generation != g) {
        bail!(
            "sandbox disk identity generation {} disagrees with active generation {:?}; inspect active.json before resetting",
            id.generation,
            active.active_generation
        );
    }
    if active.enrolled_public_key.as_deref().is_some_and(|e| e != id.public_key) {
        bail!("sandbox disk identity key disagrees with enrolled active state; inspect active.json before resetting");
    }
    Ok(Some(yori_sandbox::parse_public_key(&id.public_key)?.to_string()))
}

fn verify_sweep_reset_identities(
    mgr: &SandboxManager,
    orphan_primary: Option<(u64, Option<&str>)>,
    extra_keys: &[String],
    sweep_generations: &[u64],
    sweep_identities: &[(u64, String)],
) -> Result<()> {
    for &gen_id in sweep_generations {
        let recorded = recorded_sweep_key(gen_id, orphan_primary, sweep_identities);
        let disk_key = match mgr.load_generation_identity(gen_id) {
            yori_sandbox::IdentityLoad::Valid(id) => id.public_key,
            yori_sandbox::IdentityLoad::Corrupt(why) if why.contains("declares generation") => {
                bail!("{why}; inspect active.json and run Reset disk again");
            }
            yori_sandbox::IdentityLoad::Missing | yori_sandbox::IdentityLoad::Corrupt(_) => {
                if recorded.is_some() && generation_has_disk_data(&mgr.paths().generation_dir(gen_id)) {
                    bail!(
                        "sandbox generation gen-{gen_id} identity is missing or unreadable while disk data still exists; inspect active.json and run Reset disk again"
                    );
                }
                continue;
            }
        };
        let matches = if !sweep_identities.is_empty() {
            recorded == Some(disk_key.as_str())
        } else {
            recorded == Some(disk_key.as_str()) || extra_keys.iter().any(|k| k == &disk_key)
        };
        if !matches {
            bail!(
                "sandbox generation gen-{gen_id} identity does not match interrupted reset intent; inspect active.json and run Reset disk again"
            );
        }
    }
    Ok(())
}

fn recorded_sweep_key<'a>(
    gen_id: u64,
    orphan_primary: Option<(u64, Option<&'a str>)>,
    sweep_identities: &'a [(u64, String)],
) -> Option<&'a str> {
    if !sweep_identities.is_empty() {
        sweep_identities.iter().find(|(id, _)| *id == gen_id).map(|(_, k)| k.as_str())
    } else {
        orphan_primary.filter(|(g, _)| *g == gen_id).and_then(|(_, k)| k)
    }
}

pub(super) fn generation_has_disk_data(dir: &std::path::Path) -> bool {
    ["disk.img", "rootfs.img", "identity.json", "state.json"].iter().any(|name| {
        !matches!(
            std::fs::symlink_metadata(dir.join(name)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound
        )
    })
}

#[cfg(test)]
#[path = "recovery_identity_tests.rs"]
mod recovery_identity_tests;
