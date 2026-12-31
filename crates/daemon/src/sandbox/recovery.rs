//! Startup sandbox intent recovery and adopted live-supervisor authentication.

use super::trust::{check_existing_disk_identity, persisted_key};
use super::worker::EnrollRequest;
use crate::Daemon;
use crate::log::log;
use std::sync::Arc;
use yori_sandbox::{ActiveState, LifecycleIntent, OperationOutcome, SandboxEndpoint, SandboxManager, SandboxPhase};

impl Daemon {
    /// Recover any interrupted operation or durable `LifecycleIntent` left
    /// behind by a crash or handover before this daemon started.
    pub(super) async fn recover_sandbox_intent(&self, mgr: &Arc<SandboxManager>) {
        let mut active = match mgr.active_state() {
            Ok(a) => a,
            Err(e) => {
                log!(self.config.log, "yori: sandbox state could not be read: {e}");
                return;
            }
        };
        if let Some((op_id, action)) = active.active_operation.take() {
            active.next_operation_id = active.next_operation_id.max(op_id + 1);
            active.last_operation = Some(OperationOutcome {
                id: op_id,
                action,
                ok: false,
                error: Some("daemon restarted while sandbox operation was in progress".into()),
            });
            let _ = mgr.save_active_state(&active);
        }
        let Some(intent) = active.intent.clone() else { return };
        match intent {
            LifecycleIntent::Resetting { generation, public_key } => {
                if !mgr.is_supported() {
                    log!(self.config.log, "yori: deferring pending sandbox reset recovery on unsupported host");
                    return;
                }
                self.finish_reset_intent(mgr, active, generation, public_key).await;
            }
            LifecycleIntent::Starting { generation } => {
                self.finish_start_intent(mgr, active, generation).await;
            }
        }
    }

    /// Reconcile `trust.json`'s `is_sandbox` flag on startup for an already-paired
    /// legacy v0.2.x loopback sandbox machine without granting any new pairing.
    pub(super) async fn reconcile_legacy_sandbox_classification(&self, mgr: &Arc<SandboxManager>) {
        let Ok(active) = mgr.active_state() else { return };
        if active.legacy_dir.is_none() {
            return;
        }
        let Ok(Some(key)) = persisted_key(&active, mgr.paths()) else { return };
        let _one = self.trust.changing.lock().await;
        let needs_flag = self
            .store(|t| t.machine(&key).is_some_and(|m| !m.is_sandbox && super::trust::is_loopback_only(&m.addresses)))
            .unwrap_or(false);
        if needs_flag {
            let _ = self.write_trust(move |t| t.set_machine_sandbox(&key, true)).await;
        }
    }

    async fn finish_reset_intent(
        &self,
        mgr: &Arc<SandboxManager>,
        active: ActiveState,
        generation: u64,
        key: Option<String>,
    ) {
        let is_legacy = active.legacy_dir.is_some();
        if active.active_generation == Some(generation) {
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
                return;
            }
        }
        let cleanup_key = key.or_else(|| active.enrolled_public_key.clone());
        if let Some(key_str) = cleanup_key.as_deref()
            && let Ok(parsed) = yori_sandbox::parse_public_key(key_str)
            && let Err(e) = self.forget_sandbox_machine(parsed, is_legacy).await
        {
            log!(self.config.log, "yori: sandbox reset trust cleanup failed: {e:#}");
            return;
        }
        let m = mgr.clone();
        if let Err(e) = tokio::task::spawn_blocking(move || m.wipe_stopped_generation(Some(generation)))
            .await
            .map_err(anyhow::Error::from)
            .and_then(|r| r.map_err(anyhow::Error::from))
        {
            log!(self.config.log, "yori: sandbox reset recovery failed: {e:#}");
        }
    }

    /// Never commit `trust.json` without live QUIC proof-of-possession: simply
    /// clear the interrupted `Starting` intent and let adopted live-VM
    /// authentication verify any running supervisor.
    async fn finish_start_intent(&self, mgr: &Arc<SandboxManager>, mut active: ActiveState, generation: u64) {
        if active.active_generation == Some(generation) {
            active.intent = None;
            let _ = mgr.save_active_state(&active);
        }
    }

    /// Authenticate a running supervisor adopted on daemon startup/refresh
    /// before ever publishing `Phase::Running`.
    pub(super) async fn authenticate_adopted_running(self: Arc<Self>, generation: u64, endpoint: SandboxEndpoint) {
        let _guard = self.sandbox.worker_lock.lock().await;
        if self.ensure_sandbox_unsealed().is_err() {
            return;
        }
        let Ok(mgr) = self.sandbox_manager() else { return };
        let cfg = self.sandbox.state.lock().unwrap().config.clone();
        let Ok(active) = mgr.active_state() else { return };
        if active.active_generation.unwrap_or(1) != generation
            || matches!(active.intent, Some(LifecycleIntent::Resetting { .. }))
        {
            return;
        }
        if let Err(why) = check_existing_disk_identity(&active, mgr.paths()) {
            self.record_auth_failure(SandboxPhase::IdentityMismatch, why.to_string());
            return;
        }
        let Ok(host_key) = self.identity.device_key() else { return };
        let expected_existing = match persisted_key(&active, mgr.paths()) {
            Ok(k) => k,
            Err(why) => {
                self.record_auth_failure(SandboxPhase::IdentityMismatch, why.to_string());
                return;
            }
        };
        let req = EnrollRequest {
            cfg: &cfg,
            host_key: &host_key,
            endpoint: &endpoint,
            expected_existing,
            generation,
            allow_legacy_adoption: active.legacy_dir.is_some(),
        };
        if let Err(err) = self.authenticate_and_enroll(&mgr, req).await {
            self.record_auth_failure(SandboxPhase::IdentityMismatch, format!("{err:#}"));
        } else {
            let _ = self.refresh_sandbox_snapshot(&mgr).await;
            self.sandbox.tell();
        }
    }
}
