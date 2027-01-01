//! Durable operation reservation and outcome persistence for sandbox lifecycle RPCs.

use super::reset_state::{plan_reset_intent, reset_generation_matches, synthetic_recovery_reset_state};
use crate::Daemon;
use anyhow::{Result, bail};
use std::sync::Arc;
use yori_sandbox::{ActiveState, OperationOutcome, SandboxManager};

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
            load_missing_metadata_active(mgr, kind, expected_generation)
        }
        Err(err) => Err(anyhow::Error::from(err)),
    }
}

fn load_missing_metadata_active(
    mgr: &SandboxManager,
    kind: yori_sandbox::OperationKind,
    expected_generation: Option<u64>,
) -> Result<ActiveState> {
    if !mgr.is_supported() {
        bail!("sandbox operation is not supported on this host");
    }
    if expected_generation.is_some_and(|want| want != 0) {
        bail!("sandbox generation changed; refresh and retry");
    }
    if kind == yori_sandbox::OperationKind::Stop {
        // Keep active_generation = None, next_generation = 1 so orphan
        // RecoveryRequired stays enforced while durably recording Stop.
        return Ok(ActiveState::default());
    }
    let synthetic = synthetic_recovery_reset_state(mgr)?;
    if expected_generation.is_some() && synthetic.intent.is_some() {
        bail!(
            "sandbox metadata (active.json) is missing while orphaned generations exist on disk; pass --all-generations to wipe every generation"
        );
    }
    Ok(synthetic)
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
    let daemon = upgrade_unsealed_daemon(&me)?;
    let planned_reset = plan_reset_state_for_reservation(&daemon, mgr, kind, expected_generation).await?;
    let m = mgr.clone();
    tokio::task::spawn_blocking(move || -> Result<ActiveState> {
        if daemon.sandbox.is_sealed() {
            bail!("the daemon is restarting; try again in a moment");
        }
        let mut active = resolve_reservation_active(&m, planned_reset, kind, expected_generation)?;
        active.next_operation_id = active.next_operation_id.max(op_id + 1);
        active.active_operation = Some((op_id, kind));
        save_reservation_checked(&daemon, &m, &active, op_id, kind)?;
        Ok(active)
    })
    .await
    .map_err(anyhow::Error::from)
    .and_then(|r| r)
}

fn upgrade_unsealed_daemon(me: &std::sync::Weak<Daemon>) -> Result<Arc<Daemon>> {
    let Some(daemon) = me.upgrade() else {
        bail!("the daemon is restarting; try again in a moment");
    };
    if daemon.sandbox.is_sealed() {
        bail!("the daemon is restarting; try again in a moment");
    }
    Ok(daemon)
}

async fn plan_reset_state_for_reservation(
    daemon: &Daemon,
    mgr: &Arc<SandboxManager>,
    kind: yori_sandbox::OperationKind,
    expected_generation: Option<u64>,
) -> Result<Option<ActiveState>> {
    if kind != yori_sandbox::OperationKind::ResetDisk {
        return Ok(None);
    }
    let m = mgr.clone();
    let mut plan = tokio::task::spawn_blocking(move || plan_reset_intent(&m, expected_generation)).await??;
    daemon.augment_reset_plan_with_sandbox_machines(&mut plan).await?;
    Ok(plan.state_to_commit)
}

fn resolve_reservation_active(
    m: &SandboxManager,
    planned_reset: Option<ActiveState>,
    kind: yori_sandbox::OperationKind,
    expected_generation: Option<u64>,
) -> Result<ActiveState> {
    if let Some(state) = planned_reset {
        return Ok(state);
    }
    let loaded = load_active_for_operation(m, kind, expected_generation)?;
    if !reset_generation_matches(&loaded, expected_generation) {
        bail!("sandbox generation changed; refresh and retry");
    }
    Ok(loaded)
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
