//! Background sandbox lifecycle execution, proof-of-possession QUIC
//! verification, collision-checked `trust.json` enrollment, and startup intent
//! recovery.

use super::AuthenticatedEndpoint;
use super::trust::{check_existing_disk_identity, persisted_key, verify_guest_quic_possession};
use crate::Daemon;
use crate::log::log;
use anyhow::{Context as _, Result, bail};
use std::sync::Arc;
use std::time::{Duration, Instant};
use yori_net::{DeviceKey, PublicKey};
use yori_sandbox::{
    ActiveState, HostIdentity, LifecycleIntent, OperationKind, OperationOutcome, PersistedSandboxIdentity,
    ProgressStage, SandboxConfig, SandboxEndpoint, SandboxManager, SandboxPhase, SandboxProgress, SandboxStatus,
};

const PROGRESS_THROTTLE: Duration = Duration::from_millis(120);

impl Daemon {
    /// Recover any durable `LifecycleIntent` left behind by a crash or handover
    /// before this daemon started.
    pub(super) async fn recover_sandbox_intent(&self, mgr: &Arc<SandboxManager>) {
        let active = match mgr.active_state() {
            Ok(a) => a,
            Err(e) => {
                log!(self.config.log, "yori: sandbox state could not be read: {e}");
                return;
            }
        };
        let Some(intent) = active.intent.clone() else { return };
        match intent {
            LifecycleIntent::Resetting { generation, public_key } => {
                self.finish_reset_intent(mgr, active, generation, public_key).await;
            }
            LifecycleIntent::Starting { generation } => {
                self.finish_start_intent(mgr, active, generation).await;
            }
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
            let _ = tokio::task::spawn_blocking(move || m.stop()).await;
        }
        if let Some(key_str) = key.as_deref()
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
        let Ok(mgr) = self.sandbox_manager() else { return };
        let (cfg, active) = {
            let s = self.sandbox.state.lock().unwrap();
            (s.config.clone(), s.active.clone())
        };
        if active.active_generation.unwrap_or(1) != generation {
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

    /// Execute a queued sandbox lifecycle operation serialized by `worker_lock`.
    pub(super) async fn run_sandbox_action(self: Arc<Self>, op_id: u64, kind: OperationKind) {
        let _guard = self.sandbox.worker_lock.lock().await;
        let result = match kind {
            OperationKind::Start => self.do_sandbox_start().await,
            OperationKind::Stop => self.do_sandbox_stop().await,
            OperationKind::Restart => self.do_sandbox_restart().await,
            OperationKind::ResetDisk => self.do_sandbox_reset().await,
            OperationKind::RepairImage => self.do_sandbox_repair().await,
        };
        let (ok, error) = match result {
            Ok(()) => (true, None),
            Err(e) => (false, Some(format!("{e:#}"))),
        };
        self.finish_sandbox_operation(OperationOutcome { id: op_id, action: kind, ok, error }).await;
    }

    async fn do_sandbox_start(&self) -> Result<()> {
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        let (cfg, active) = {
            let s = self.sandbox.state.lock().unwrap();
            (s.config.clone(), s.active.clone())
        };
        check_existing_disk_identity(&active, mgr.paths())?;
        let expected_existing = persisted_key(&active, mgr.paths())?;

        let host_key = self.identity.device_key().map_err(|why| anyhow::anyhow!("host key unavailable: {why}"))?;
        let host = HostIdentity {
            public_key: host_key.public().to_string(),
            host_name: self.identity.name().to_string(),
            linux_daemon_bin: None,
        };
        self.set_sandbox_progress(SandboxProgress::with_stage(ProgressStage::Booting, "Starting sandbox…"));
        let status = self.run_start_blocking(mgr.clone(), cfg.clone(), host).await?;
        let endpoint = status.endpoint.clone().context("sandbox booted without reporting an endpoint")?;

        let latest = mgr.active_state().map_err(anyhow::Error::from)?;
        let generation = latest.active_generation.unwrap_or(1);
        self.set_sandbox_progress(SandboxProgress::with_stage(
            ProgressStage::Authenticating,
            "Verifying sandbox identity over QUIC…",
        ));
        let enroll = EnrollRequest {
            cfg: &cfg,
            host_key: &host_key,
            endpoint: &endpoint,
            expected_existing,
            generation,
            allow_legacy_adoption: latest.legacy_dir.is_some(),
        };
        self.authenticate_and_enroll(&mgr, enroll).await
    }

    async fn run_start_blocking(
        &self,
        mgr: Arc<SandboxManager>,
        cfg: SandboxConfig,
        host: HostIdentity,
    ) -> Result<SandboxStatus> {
        let me = self.me.clone();
        tokio::task::spawn_blocking(move || {
            if me.upgrade().is_none_or(|d| d.sandbox.is_sealed()) {
                return Err(anyhow::anyhow!("the daemon is restarting; try again in a moment"));
            }
            let mut last_push = Instant::now() - PROGRESS_THROTTLE;
            let mut last_stage = None;
            mgr.start_with_progress(&cfg, &host, &mut |progress| {
                let now = Instant::now();
                if last_stage != Some(progress.stage) || now.duration_since(last_push) >= PROGRESS_THROTTLE {
                    last_stage = Some(progress.stage);
                    last_push = now;
                    if let Some(d) = me.upgrade() {
                        d.set_sandbox_progress(progress);
                    }
                }
            })
            .map_err(anyhow::Error::from)
        })
        .await?
    }

    async fn authenticate_and_enroll(&self, mgr: &Arc<SandboxManager>, req: EnrollRequest<'_>) -> Result<()> {
        let candidate = self.verify_candidate_key(req).await?;
        let active = mgr.active_state().map_err(anyhow::Error::from)?;
        if active.active_generation.unwrap_or(1) != req.generation {
            bail!("sandbox generation changed during authentication");
        }
        let persisted = PersistedSandboxIdentity {
            generation: req.generation,
            public_key: candidate.to_string(),
            fingerprint: candidate.fingerprint().hex(),
        };
        let _one = self.trust.changing.lock().await;
        self.ensure_sandbox_unsealed()?;
        self.check_key_collision(&candidate, req.expected_existing, req.allow_legacy_adoption)?;
        active.save_identity(mgr.paths(), &persisted).map_err(anyhow::Error::from)?;
        self.commit_sandbox_trust_locked(candidate, &req.cfg.name, &req.endpoint.udp_addr).await?;

        let mut cleared = active;
        cleared.intent = None;
        mgr.save_active_state(&cleared).map_err(anyhow::Error::from)?;
        let mut s = self.sandbox.state.lock().unwrap();
        s.authenticated = Some(AuthenticatedEndpoint {
            generation: req.generation,
            public_key: candidate,
            udp_addr: req.endpoint.udp_addr.clone(),
        });
        s.auth_failure = None;
        Ok(())
    }

    async fn verify_candidate_key(&self, req: EnrollRequest<'_>) -> Result<PublicKey> {
        let candidate = yori_sandbox::parse_public_key(&req.endpoint.public_key)
            .map_err(|e| anyhow::anyhow!("guest reported an invalid Ed25519 key: {e}"))?;
        if req.expected_existing.is_some_and(|expected| candidate != expected) {
            self.record_auth_failure(
                SandboxPhase::IdentityMismatch,
                "sandbox guest key changed from persisted identity; use Reset disk".into(),
            );
            bail!("sandbox guest key changed from persisted identity; use Reset disk");
        }
        if candidate == req.host_key.public() {
            bail!("refusing to enroll sandbox claiming this host's own device key");
        }
        verify_guest_quic_possession(req.host_key.clone(), &req.endpoint.udp_addr, candidate).await?;
        Ok(candidate)
    }

    async fn do_sandbox_stop(&self) -> Result<()> {
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        self.set_sandbox_progress(SandboxProgress::with_stage(ProgressStage::Stopping, "Stopping sandbox…"));
        tokio::task::spawn_blocking(move || mgr.stop()).await??;
        let mut s = self.sandbox.state.lock().unwrap();
        s.authenticated = None;
        s.auth_failure = None;
        Ok(())
    }

    async fn do_sandbox_restart(&self) -> Result<()> {
        self.do_sandbox_stop().await?;
        self.do_sandbox_start().await
    }

    async fn do_sandbox_reset(&self) -> Result<()> {
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        let (generation, is_legacy, old_key) = record_reset_intent(&mgr)?;
        self.set_sandbox_progress(SandboxProgress::with_stage(ProgressStage::Resetting, "Resetting sandbox disk…"));
        let stop_mgr = mgr.clone();
        tokio::task::spawn_blocking(move || stop_mgr.stop()).await??;
        if let Some(key) = old_key {
            self.forget_sandbox_machine(key, is_legacy).await?;
        }
        self.ensure_sandbox_unsealed()?;
        let wipe_mgr = mgr.clone();
        tokio::task::spawn_blocking(move || wipe_mgr.wipe_stopped_generation(generation)).await??;
        let mut s = self.sandbox.state.lock().unwrap();
        s.authenticated = None;
        s.auth_failure = None;
        Ok(())
    }

    async fn do_sandbox_repair(&self) -> Result<()> {
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        self.set_sandbox_progress(SandboxProgress::with_stage(
            ProgressStage::DownloadingImage,
            "Repairing sandbox base image…",
        ));
        let me = self.me.clone();
        tokio::task::spawn_blocking(move || {
            if me.upgrade().is_none_or(|d| d.sandbox.is_sealed()) {
                return Err(anyhow::anyhow!("the daemon is restarting; try again in a moment"));
            }
            let mut last_push = Instant::now() - PROGRESS_THROTTLE;
            mgr.repair_base_image_with_progress(&mut |progress| {
                let now = Instant::now();
                if now.duration_since(last_push) >= PROGRESS_THROTTLE {
                    last_push = now;
                    if let Some(d) = me.upgrade() {
                        d.set_sandbox_progress(progress);
                    }
                }
            })
            .map_err(anyhow::Error::from)
        })
        .await??;
        Ok(())
    }

    async fn finish_sandbox_operation(&self, outcome: OperationOutcome) {
        if let Ok(mgr) = self.sandbox_manager() {
            if !self.sandbox.is_sealed()
                && let Ok(mut active) = mgr.active_state()
            {
                active.last_operation = Some(outcome.clone());
                let _ = mgr.save_active_state(&active);
            }
            self.refresh_sandbox_from(&mgr).await;
        }
        let mut s = self.sandbox.state.lock().unwrap();
        s.busy = false;
        s.progress = None;
        s.active.last_operation = Some(outcome);
        drop(s);
        self.sandbox.tell();
    }

    fn set_sandbox_progress(&self, progress: SandboxProgress) {
        self.sandbox.state.lock().unwrap().progress = Some(progress);
        self.sandbox.tell();
    }

    fn record_auth_failure(&self, phase: SandboxPhase, detail: String) {
        let mut s = self.sandbox.state.lock().unwrap();
        s.authenticated = None;
        s.auth_failure = Some((phase.clone(), detail.clone()));
        s.live.phase = phase;
        s.live.detail = Some(detail);
        s.live.endpoint = None;
        drop(s);
        self.sandbox.tell();
    }
}

fn record_reset_intent(mgr: &SandboxManager) -> Result<(Option<u64>, bool, Option<PublicKey>)> {
    let mut active = mgr.active_state().map_err(anyhow::Error::from)?;
    let generation = active.active_generation;
    let is_legacy = active.legacy_dir.is_some();
    let old_key = persisted_key(&active, mgr.paths()).ok().flatten();
    if let Some(gen_id) = generation {
        active.intent =
            Some(LifecycleIntent::Resetting { generation: gen_id, public_key: old_key.map(|k| k.to_string()) });
        mgr.save_active_state(&active).map_err(anyhow::Error::from)?;
    }
    Ok((generation, is_legacy, old_key))
}

#[derive(Clone, Copy)]
struct EnrollRequest<'a> {
    cfg: &'a SandboxConfig,
    host_key: &'a DeviceKey,
    endpoint: &'a SandboxEndpoint,
    expected_existing: Option<PublicKey>,
    generation: u64,
    allow_legacy_adoption: bool,
}
