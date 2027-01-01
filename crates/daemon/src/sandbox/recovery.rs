//! Startup sandbox intent recovery, handover fencing, and operation state helpers.

use super::trust::persisted_key;
use crate::Daemon;
use crate::log::log;
use anyhow::{Result, bail};
use std::sync::Arc;
use yori_sandbox::{ActiveState, LifecycleIntent, OperationOutcome, SandboxManager, SandboxPaths, SandboxPhase};

impl Daemon {
    /// Seal sandbox workers, cancel in-flight downloads/launches, and wait
    /// briefly for any active blocking worker to unwind before normal daemon exit.
    /// Acquires `worker_lock` before `config_lock` to match `worker.rs`.
    pub async fn shutdown_sandbox(&self) {
        self.sandbox.seal();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let _work = self.sandbox.worker_lock.lock().await;
            let _cfg = self.sandbox.config_lock.lock().await;
        })
        .await;
    }

    /// Non-mutating preflight check for `yori restart --check` / `yori update`.
    pub(crate) fn check_sandbox_idle_for_handover(&self) -> Result<()> {
        let Ok(_cfg) = self.sandbox.config_lock.try_lock() else {
            bail!("a sandbox configuration update is in progress; retry handover once it finishes");
        };
        let Ok(_work) = self.sandbox.worker_lock.try_lock() else {
            bail!("a sandbox operation is in progress; retry handover once it finishes");
        };
        if self.sandbox.state.lock().unwrap().busy {
            bail!("a sandbox operation is in progress; retry handover once it finishes");
        }
        Ok(())
    }

    /// Atomically confirm no sandbox config update or worker is active, then
    /// seal while holding both locks in `worker_lock` -> `config_lock` order so
    /// a blocked config validation or active worker refuses handover immediately.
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
            let outcome = OperationOutcome {
                id: op_id,
                action,
                ok: false,
                error: Some("daemon restarted while sandbox operation was in progress".into()),
            };
            active.last_operation = Some(outcome.clone());
            if let Err(err) =
                self.sandbox.commit_disk_if_unsealed(|| mgr.save_active_state(&active).map_err(anyhow::Error::from))
            {
                self.record_recovery_persist_failure(outcome, err);
            }
        }
        let Some(intent) = active.intent.clone() else { return };
        match intent {
            LifecycleIntent::Resetting { generation, public_key, extra_public_keys, orphan_only, .. } => {
                let Some((op_id, action)) = reset_op else {
                    log!(self.config.log, "yori: leaving incomplete sandbox reset in RecoveryRequired until confirmed");
                    return;
                };
                let reset = ResetRecovery {
                    active,
                    generation,
                    public_key,
                    extra_keys: extra_public_keys,
                    orphan_only,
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
    /// Blocks any persisted sandbox key from inbound host admission regardless
    /// of whether an outbound machine entry is still present.
    pub(super) async fn reconcile_legacy_sandbox_classification(&self, mgr: &Arc<SandboxManager>) {
        let (key, is_legacy) = match mgr.inspect_active_state() {
            Ok(active) => (resolve_persisted_sandbox_key(&active, mgr.paths()), active.legacy_dir.is_some()),
            Err(_) => (yori_sandbox::instance::discover_legacy_identity_key(mgr.paths()), true),
        };
        let Some(key) = key else { return };
        let _one = self.trust.changing.lock().await;
        self.identity.block_sandbox_key(Some(key));
        self.sandbox.state.lock().unwrap().legacy_sandbox_key = Some(key);
        self.warn_if_legacy_sandbox_has_host_grant(&key);
        if !is_legacy {
            return;
        }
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
        s.host_grant_warning_key = Some(*key);
        if !s.migration_problems.iter().any(|p| p.contains("host device or session-member")) {
            s.migration_problems.push(format!(
                "sandbox key {hex} also has a host device or session-member grant; inbound host access is blocked — remove that grant with `yori trust rm {hex}`"
            ));
        }
    }

    pub(super) fn clear_resolved_host_grant_conflict(&self) {
        let Some(k) = self.sandbox.state.lock().unwrap().host_grant_warning_key else { return };
        if !self.store(|t| t.device(&k).is_none() && t.member(&k).is_none()).unwrap_or(false) {
            return;
        }
        let mut s = self.sandbox.state.lock().unwrap();
        s.migration_problems.retain(|p| !p.contains("host device or session-member"));
        s.host_grant_warning_key = None;
        if s.auth_failure
            .as_ref()
            .is_some_and(|(_, m)| m.contains("collides with an existing trusted device or member"))
        {
            (s.auth_failure, s.auth_failed_endpoint, s.auth_retry_after) = (None, None, None);
            if s.live.phase == SandboxPhase::IdentityMismatch {
                s.live.phase = SandboxPhase::Authenticating;
            }
        }
    }

    async fn finish_reset_intent(&self, mgr: &Arc<SandboxManager>, reset: ResetRecovery) -> Result<()> {
        let ResetRecovery { active, generation, public_key: key, extra_keys, orphan_only, reset_op } = reset;
        let is_legacy = active.legacy_dir.is_some();
        let active_matches = !orphan_only && active.active_generation == Some(generation);
        let orphan_only_sweep = orphan_only && active.active_generation.is_none();
        if !active_matches && !orphan_only_sweep {
            let why = if orphan_only {
                format!(
                    "conflicting orphan-only sandbox reset intent alongside active generation {:?}; inspect active.json before resetting",
                    active.active_generation
                )
            } else {
                format!(
                    "stale sandbox reset intent for generation {generation} does not match active generation {:?}; inspect active.json before resetting",
                    active.active_generation
                )
            };
            log!(self.config.log, "yori: {why}");
            self.record_auth_failure(SandboxPhase::RecoveryRequired, why.clone());
            bail!(why);
        }
        let m = mgr.clone();
        let stopped = tokio::task::spawn_blocking(move || m.stop())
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
        let mut all_keys = std::collections::BTreeSet::new();
        for k in key.into_iter().chain(extra_keys).chain(active.enrolled_public_key.clone()) {
            all_keys.insert(k);
        }
        for key_str in all_keys {
            if let Ok(parsed) = yori_sandbox::parse_public_key(&key_str)
                && let Err(e) = self.forget_sandbox_machine(parsed, is_legacy).await
            {
                log!(self.config.log, "yori: sandbox reset trust cleanup failed: {e:#}");
                return Err(e);
            }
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
        // `Some(0)` requires `active_generation == None` under `instance_lock`,
        // preventing an orphan-only sweep from deleting a newer active disk.
        let expected = Some(if active_matches { generation } else { 0 });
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

    /// Never commit `trust.json` without live QUIC proof-of-possession.
    /// Preserve `fresh_generation: true` while first-boot identity has not been
    /// written yet so adopted live-VM authentication or a subsequent Start can
    /// finish first enrollment without weakening checks on existing disks.
    async fn finish_start_intent(
        &self,
        mgr: &Arc<SandboxManager>,
        mut active: ActiveState,
        generation: u64,
        fresh_generation: bool,
    ) {
        if active.active_generation != Some(generation) {
            return;
        }
        if fresh_generation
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
    orphan_only: bool,
    reset_op: Option<(u64, yori_sandbox::OperationKind)>,
}

fn resolve_persisted_sandbox_key(active: &ActiveState, paths: &SandboxPaths) -> Option<yori_net::PublicKey> {
    persisted_key(active, paths)
        .ok()
        .flatten()
        .or_else(|| active.enrolled_public_key.as_deref().and_then(|s| yori_sandbox::parse_public_key(s).ok()))
}

fn peek_recoverable_reset_op(active: &ActiveState, supported: bool) -> Option<(u64, yori_sandbox::OperationKind)> {
    (supported && matches!(active.intent, Some(LifecycleIntent::Resetting { .. })))
        .then_some(active.active_operation)
        .flatten()
        .filter(|(_, k)| *k == yori_sandbox::OperationKind::ResetDisk)
}
