//! Startup sandbox intent recovery, handover fencing, and operation state helpers.

use super::trust::persisted_key;
use crate::Daemon;
use crate::log::log;
use anyhow::{Result, bail};
use std::sync::Arc;
use yori_sandbox::{ActiveState, LifecycleIntent, OperationOutcome, SandboxManager, SandboxPaths, SandboxPhase};

impl Daemon {
    /// Seal sandbox workers, cancel in-flight ops, and drain durable disk commits.
    /// Returns `false` if a disk commit thread remained stalled past the timeout.
    pub async fn shutdown_sandbox(&self) -> bool {
        self.shutdown_sandbox_with_timeout(std::time::Duration::from_secs(5)).await
    }
    pub(super) async fn shutdown_sandbox_with_timeout(&self, wait: std::time::Duration) -> bool {
        self.sandbox.begin_seal();
        let workers_drained = tokio::time::timeout(wait, async {
            let _work = self.sandbox.worker_lock.lock().await;
            let _cfg = self.sandbox.config_lock.lock().await;
        })
        .await
        .is_ok();
        let Some(d) = self.me.upgrade() else { return workers_drained };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let spawn = std::thread::Builder::new().name("sandbox-commit-drain".into()).spawn(move || {
            d.sandbox.wait_disk_commits();
            let _ = tx.send(());
        });
        workers_drained && spawn.is_ok() && tokio::time::timeout(wait, rx).await.is_ok()
    }
    /// Non-mutating preflight check for `yori restart --check` / `yori update`.
    pub(crate) fn check_sandbox_idle_for_handover(&self) -> Result<()> {
        if self.sandbox.config_lock.try_lock().is_err() {
            bail!("a sandbox configuration update is in progress; retry handover once it finishes");
        }
        if self.sandbox.worker_lock.try_lock().is_err() || self.sandbox.state.lock().unwrap().busy {
            bail!("a sandbox operation is in progress; retry handover once it finishes");
        }
        Ok(())
    }
    /// Confirm no config update or worker is active, then seal in `worker_lock` -> `config_lock` order.
    pub(crate) async fn drain_sandbox_for_handover(&self) -> Result<()> {
        let Ok(_work) = self.sandbox.worker_lock.try_lock() else {
            bail!("a sandbox operation is in progress; retry handover once it finishes");
        };
        let Ok(_cfg) = self.sandbox.config_lock.try_lock() else {
            bail!("a sandbox configuration update is in progress; retry handover once it finishes");
        };
        if self.sandbox.state.lock().unwrap().busy {
            bail!("a sandbox operation is in progress; retry handover once it finishes");
        }
        self.sandbox.seal();
        Ok(())
    }

    pub(crate) fn resume_sandbox_observer_if_watched(&self) {
        self.ensure_supervisor_observer();
    }

    /// Recover any interrupted operation or durable `LifecycleIntent` left
    /// behind by a crash or handover before this daemon started.
    pub(super) async fn recover_sandbox_intent(&self, mgr: &Arc<SandboxManager>) {
        let mut active = match self.load_or_migrate_startup_state(mgr).await {
            Ok(a) => a,
            Err(e) => {
                log!(self.config.log, "yori: sandbox state could not be read: {e}");
                return;
            }
        };
        let reset_op = peek_recoverable_reset_op(&active, mgr.is_supported());
        if reset_op.is_none()
            && let Some((op_id, action)) = active.active_operation.take()
        {
            active.next_operation_id = active.next_operation_id.max(op_id + 1);
            let superseded = active.last_operation.as_ref().is_some_and(|last| op_id <= last.id);
            let outcome = OperationOutcome {
                id: op_id,
                action,
                ok: false,
                error: Some("daemon restarted while sandbox operation was in progress".into()),
            };
            if !superseded {
                active.last_operation = Some(outcome.clone());
            }
            if let Err(err) =
                self.sandbox.commit_disk_if_unsealed(|| mgr.save_active_state(&active).map_err(anyhow::Error::from))
            {
                self.record_recovery_persist_failure(outcome, err);
            }
        }
        let Some(intent) = active.intent.clone() else { return };
        match intent {
            LifecycleIntent::Resetting { generation, public_key, extra_public_keys, sweep_legacy, .. } => {
                let Some((op_id, action)) = reset_op else {
                    log!(self.config.log, "yori: leaving incomplete sandbox reset in RecoveryRequired until confirmed");
                    return;
                };
                let reset = ResetRecovery {
                    active,
                    generation,
                    public_key,
                    extra_keys: extra_public_keys,
                    sweep_legacy_key: sweep_legacy.and_then(|t| t.public_key),
                    reset_op,
                };
                let res = self.finish_reset_intent(mgr, reset).await;
                self.record_recovered_reset_outcome(mgr, op_id, action, res);
            }
            LifecycleIntent::Starting { generation, fresh_generation } => {
                self.finish_start_intent(mgr, active, generation, fresh_generation).await;
            }
        }
    }
    async fn load_or_migrate_startup_state(&self, mgr: &Arc<SandboxManager>) -> Result<ActiveState> {
        let _cfg_guard = self.sandbox.config_lock.lock().await;
        let (m, me) = (mgr.clone(), self.me.clone());
        let migrated = tokio::task::spawn_blocking(move || {
            let d = me.upgrade().ok_or_else(|| anyhow::anyhow!("daemon shutting down"))?;
            d.sandbox.commit_disk_if_unsealed(|| m.active_state().map_err(anyhow::Error::from))
        })
        .await?;
        match migrated {
            Ok(a) => Ok(a),
            Err(err) => {
                log!(self.config.log, "yori: sandbox migration deferred: {err:#}");
                let m = mgr.clone();
                tokio::task::spawn_blocking(move || m.inspect_active_state().map_err(anyhow::Error::from)).await?
            }
        }
    }

    /// Reconcile `trust.json`'s `is_sandbox` flag on startup for an already-paired
    /// legacy v0.2.x loopback sandbox machine without granting any new pairing.
    /// Blocks EVERY persisted sandbox key (active, legacy, and orphaned native
    /// generations) from inbound host admission and new host/machine grants.
    pub(super) async fn reconcile_legacy_sandbox_classification(&self, mgr: &Arc<SandboxManager>) {
        let (active_key, is_legacy) = match mgr.inspect_active_state() {
            Ok(active) => (resolve_persisted_sandbox_key(&active, mgr.paths()), active.legacy_dir.is_some()),
            Err(_) => (yori_sandbox::instance::discover_legacy_identity_key(mgr.paths()), true),
        };
        let (gen_keys, scan_err) = mgr.scan_persisted_generation_keys();
        if let Some(err) = scan_err {
            let mut s = self.sandbox.state.lock().unwrap();
            let msg = format!("sandbox generation directory scan incomplete ({err}); inspect sandbox folder");
            if !s.migration_problems.contains(&msg) {
                s.migration_problems.push(msg);
            }
        }
        let mut all_keys = Vec::new();
        for k in active_key
            .into_iter()
            .chain(yori_sandbox::instance::discover_legacy_identity_keys(mgr.paths()))
            .chain(gen_keys.into_iter().filter_map(|s| yori_sandbox::parse_public_key(&s).ok()))
        {
            if !all_keys.contains(&k) {
                all_keys.push(k);
            }
        }
        if all_keys.is_empty() {
            return;
        }
        let _one = self.trust.changing.lock().await;
        self.identity.block_sandbox_keys(all_keys.iter().copied());
        self.reshare();
        all_keys.iter().for_each(|k| self.warn_if_legacy_sandbox_has_host_grant(k));
        let (Some(key), true) = (active_key, is_legacy) else { return };
        self.sandbox.state.lock().unwrap().legacy_sandbox_key = Some(key);
        let (has_entry, loopback_only, already_sandbox) = self
            .store(|t| {
                t.machine(&key).map_or((false, false, false), |m| {
                    (true, super::trust::is_loopback_only(&m.addresses), m.is_sandbox)
                })
            })
            .unwrap_or((false, false, false));
        if !has_entry {
            return;
        }
        if !already_sandbox && !loopback_only {
            let hex = key.fingerprint().hex();
            let mut s = self.sandbox.state.lock().unwrap();
            if !s.migration_problems.iter().any(|p| p.contains("non-loopback addresses")) {
                s.migration_problems.push(format!(
                    "legacy sandbox key {hex} has non-loopback addresses in trust.json; hiding non-loopback routes in memory until cleaned up"
                ));
            }
            return;
        }
        if !already_sandbox
            && loopback_only
            && let Err(err) = self.write_trust(move |t| t.set_machine_sandbox(&key, true)).await
        {
            log!(self.config.log, "yori: failed to persist legacy sandbox classification in trust.json: {err:#}");
            self.sandbox.state.lock().unwrap().migration_problems.push(format!(
                "could not persist legacy sandbox classification in trust.json ({err:#}); keeping sandbox guardrails active in memory"
            ));
        }
    }

    fn warn_if_legacy_sandbox_has_host_grant(&self, key: &yori_net::PublicKey) {
        if !self.store(|t| t.device(key).is_some() || t.member(key).is_some()).unwrap_or(false) {
            return;
        }
        let hex = key.fingerprint().hex();
        log!(self.config.log, "yori: sandbox key {hex} also has host trust; blocking inbound admission");
        let mut s = self.sandbox.state.lock().unwrap();
        if !s.host_grant_warning_keys.contains(key) {
            s.host_grant_warning_keys.push(*key);
        }
        if !s.migration_problems.iter().any(|p| p.contains(&hex) && p.contains("host device or session-member")) {
            s.migration_problems.push(format!(
                "sandbox key {hex} also has a host device or session-member grant; inbound host access is blocked — remove that grant with `yori trust rm {hex}`"
            ));
        }
    }

    async fn finish_reset_intent(&self, mgr: &Arc<SandboxManager>, reset: ResetRecovery) -> Result<()> {
        let active_matches = self.validate_reset_recovery(mgr, &reset)?;
        let ResetRecovery { active, generation, public_key: key, extra_keys, sweep_legacy_key, reset_op } = reset;
        let to_forget = super::reset_legacy::collect_reset_recovery_keys(
            &active,
            key.as_deref(),
            &extra_keys,
            sweep_legacy_key.as_deref(),
        );
        self.ensure_no_host_grants_for_reset(&to_forget.iter().map(|(k, _)| *k).collect::<Vec<_>>()).await?;
        let expected = yori_sandbox::ExpectedResetWipe {
            active_generation: Some(if active_matches { generation } else { 0 }),
            active_target: Some(yori_sandbox::ResetActiveTarget::from_state(&active)),
            operation_id: reset_op.map(|(id, _)| id),
            expected_intent: Some(active.intent.clone()),
        };
        let (m, stop_expected) = (mgr.clone(), expected.clone());
        let stopped = tokio::task::spawn_blocking(move || m.stop_for_verified_reset(&stop_expected))
            .await
            .map_err(anyhow::Error::from)
            .and_then(|r| r.map_err(anyhow::Error::from));
        if let Err(e) = stopped {
            log!(self.config.log, "yori: sandbox reset recovery could not stop supervisor: {e:#}");
            self.record_auth_failure(
                SandboxPhase::RecoveryRequired,
                format!("previous sandbox reset could not stop VM ({e:#}); run Reset disk again"),
            );
            return Err(e);
        }
        for (parsed, is_legacy_key) in to_forget {
            self.forget_sandbox_machine(parsed, is_legacy_key).await.map_err(|e| {
                log!(self.config.log, "yori: sandbox reset trust cleanup failed: {e:#}");
                e
            })?;
        }
        let save_err = self.patch_sandbox_enabled(mgr, false).await.err();
        let completed = reset_op.map(|(op_id, action)| OperationOutcome {
            id: op_id,
            action,
            ok: save_err.is_none(),
            error: save_err
                .as_ref()
                .map(|e| format!("sandbox disk reset completed, but saving enabled=false failed: {e:#}")),
        });
        if let Err(e) = self.wipe_generation_serialized(mgr, expected, completed).await {
            log!(self.config.log, "yori: sandbox reset recovery failed: {e:#}");
            return Err(e);
        }
        if let Some(err) = save_err {
            log!(self.config.log, "yori: sandbox reset recovery could not save enabled=false: {err:#}");
            bail!("sandbox disk reset completed, but saving enabled=false failed: {err:#}");
        }
        Ok(())
    }

    fn record_recovered_reset_outcome(
        &self,
        mgr: &Arc<SandboxManager>,
        op_id: u64,
        action: yori_sandbox::OperationKind,
        res: Result<()>,
    ) {
        let outcome = match res {
            Ok(()) => OperationOutcome { id: op_id, action, ok: true, error: None },
            Err(err) => OperationOutcome { id: op_id, action, ok: false, error: Some(err.to_string()) },
        };
        let save_res = mgr.inspect_active_state().map_err(anyhow::Error::from).and_then(|mut state| {
            if !super::reset_state::can_commit_operation_outcome(&state, &outcome) {
                return Ok(());
            }
            state.active_operation = None;
            state.next_operation_id = state.next_operation_id.max(op_id + 1);
            state.last_operation = Some(outcome.clone());
            self.sandbox.commit_disk_if_unsealed(|| mgr.save_active_state(&state).map_err(anyhow::Error::from))
        });
        if let Err(err) = save_res {
            self.record_recovery_persist_failure(outcome, err);
        }
    }

    fn record_recovery_persist_failure(&self, mut outcome: OperationOutcome, err: anyhow::Error) {
        let msg = format!("could not persist sandbox recovery outcome: {err:#}");
        log!(self.config.log, "yori: {msg}");
        (outcome.ok, outcome.error) = (false, Some(msg.clone()));
        let mut s = self.sandbox.state.lock().unwrap();
        s.persist_failure = Some(msg.clone());
        (s.authenticated, s.auth_failure) = (None, Some((SandboxPhase::RecoveryRequired, msg.clone())));
        (s.live.phase, s.live.detail, s.live.endpoint) = (SandboxPhase::RecoveryRequired, Some(msg), None);
        s.active.active_operation = None;
        s.active.last_operation = Some(outcome);
        s.lifecycle_rev += 1;
    }

    /// Never commit `trust.json` without live QUIC proof-of-possession; keep
    /// `fresh_generation` until first-boot identity is persisted.
    async fn finish_start_intent(
        &self,
        mgr: &Arc<SandboxManager>,
        mut active: ActiveState,
        generation: u64,
        fresh: bool,
    ) {
        if active.active_generation != Some(generation) {
            return;
        }
        if fresh
            && active.enrolled_public_key.is_none()
            && matches!(active.load_identity(mgr.paths()), yori_sandbox::IdentityLoad::Missing)
        {
            return;
        }
        active.intent = None;
        let _ = self.sandbox.commit_disk_if_unsealed(|| mgr.save_active_state(&active).map_err(anyhow::Error::from));
    }

    /// Include managed `is_sandbox` machine keys that unambiguously belong to
    /// the confirmed reset scope when a swept generation lacks `identity.json`.
    pub(super) async fn augment_reset_plan_with_sandbox_machines(
        &self,
        plan: &mut super::reset_state::PlannedReset,
    ) -> Result<()> {
        if !plan.sweep_unidentified_sandbox_machines {
            return Ok(());
        }
        let managed: Vec<yori_net::PublicKey> =
            self.store(|t| t.machines.iter().filter(|m| m.is_sandbox).map(|m| m.key).collect())?;
        let candidates: Vec<_> = managed.into_iter().filter(|k| !plan.preserved_keys.contains(k)).collect();
        if plan.preserved_has_unidentified && !candidates.is_empty() {
            bail!(
                "cannot identify which sandbox machine key belongs to this generation while another unidentified generation exists; run `yori sandbox reset --yes --all-generations` to reset all generations"
            );
        }
        for key in candidates {
            record_extra_reset_key(plan, key);
        }
        Ok(())
    }
}

fn record_extra_reset_key(plan: &mut super::reset_state::PlannedReset, key: yori_net::PublicKey) {
    if !plan.keys.contains(&key) {
        plan.keys.push(key);
    }
    let key_str = key.to_string();
    if let Some(active) = plan.state_to_commit.as_mut()
        && let Some(LifecycleIntent::Resetting { public_key, extra_public_keys, .. }) = &mut active.intent
        && public_key.as_deref() != Some(key_str.as_str())
        && !extra_public_keys.contains(&key_str)
    {
        extra_public_keys.push(key_str);
    }
}

struct ResetRecovery {
    active: ActiveState,
    generation: u64,
    public_key: Option<String>,
    extra_keys: Vec<String>,
    sweep_legacy_key: Option<String>,
    reset_op: Option<(u64, yori_sandbox::OperationKind)>,
}
impl Daemon {
    fn validate_reset_recovery(&self, mgr: &SandboxManager, reset: &ResetRecovery) -> Result<bool> {
        let res = super::op_state::validate_reset_recovery_target(mgr, &reset.active);
        if let Err(err) = &res {
            log!(self.config.log, "yori: {err}");
            self.record_auth_failure(SandboxPhase::RecoveryRequired, err.to_string());
        }
        res
    }
}
fn resolve_persisted_sandbox_key(active: &ActiveState, paths: &SandboxPaths) -> Option<yori_net::PublicKey> {
    persisted_key(active, paths)
        .ok()
        .flatten()
        .or_else(|| active.enrolled_public_key.as_deref().and_then(|s| yori_sandbox::parse_public_key(s).ok()))
}
fn peek_recoverable_reset_op(active: &ActiveState, supported: bool) -> Option<(u64, yori_sandbox::OperationKind)> {
    let last_id = active.last_operation.as_ref().map_or(0, |o| o.id);
    (supported && matches!(active.intent, Some(LifecycleIntent::Resetting { .. })))
        .then_some(active.active_operation)
        .flatten()
        .filter(|(id, k)| *k == yori_sandbox::OperationKind::ResetDisk && *id > last_id)
}
