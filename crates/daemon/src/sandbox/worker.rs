//! Background sandbox lifecycle execution, proof-of-possession QUIC
//! verification, collision-checked `trust.json` enrollment, and startup intent
//! recovery.

use super::AuthenticatedEndpoint;
use super::trust::{check_existing_disk_identity, persisted_key, verify_guest_quic_possession};
use crate::Daemon;
use anyhow::{Context as _, Result, bail};
use std::sync::Arc;
use std::time::{Duration, Instant};
use yori_net::{DeviceKey, PublicKey};
use yori_sandbox::{
    HostIdentity, LifecycleIntent, OperationKind, OperationOutcome, PersistedSandboxIdentity, ProgressStage,
    SandboxConfig, SandboxEndpoint, SandboxManager, SandboxPhase, SandboxProgress, SandboxStatus,
};

const PROGRESS_THROTTLE: Duration = Duration::from_millis(120);

impl Daemon {
    pub(super) async fn reserve_and_persist_operation(
        &self,
        mgr: &Arc<SandboxManager>,
        kind: OperationKind,
    ) -> Result<u64> {
        let op_id = {
            let mut s = self.sandbox.state.lock().unwrap();
            if s.busy {
                bail!("a sandbox operation is already in progress");
            }
            let op_id = s.next_op_id.max(s.active.next_operation_id).max(1);
            s.next_op_id = op_id + 1;
            s.busy = true;
            s.auth_failure = None;
            s.auth_failed_endpoint = None;
            s.lifecycle_rev += 1;
            op_id
        };
        let m = mgr.clone();
        let me = self.me.clone();
        let persisted = tokio::task::spawn_blocking(move || -> Result<()> {
            if me.upgrade().is_none_or(|d| d.sandbox.is_sealed()) {
                return Err(anyhow::anyhow!("the daemon is restarting; try again in a moment"));
            }
            let mut active = match m.active_state() {
                Ok(a) => a,
                Err(yori_sandbox::SandboxError::RecoveryRequired(_)) if kind == OperationKind::ResetDisk => {
                    let gens = yori_sandbox::instance::find_existing_generations(&m.paths().instance_root());
                    let max_gen = gens.last().copied().unwrap_or(0);
                    let first_key = m.orphaned_generation_keys().into_iter().next();
                    yori_sandbox::ActiveState {
                        next_generation: max_gen.saturating_add(1).max(1),
                        active_generation: gens.last().copied(),
                        intent: gens
                            .last()
                            .copied()
                            .map(|g| LifecycleIntent::Resetting { generation: g, public_key: first_key.clone() }),
                        enrolled_public_key: first_key,
                        ..yori_sandbox::ActiveState::default()
                    }
                }
                Err(err) => return Err(anyhow::Error::from(err)),
            };
            active.next_operation_id = active.next_operation_id.max(op_id + 1);
            active.active_operation = Some((op_id, kind));
            m.save_active_state(&active).map_err(anyhow::Error::from)
        })
        .await
        .map_err(anyhow::Error::from)
        .and_then(|r| r);
        if let Err(err) = persisted {
            let mut s = self.sandbox.state.lock().unwrap();
            s.busy = false;
            s.lifecycle_rev += 1;
            return Err(err);
        }
        Ok(op_id)
    }

    /// Execute a queued sandbox lifecycle operation while holding the
    /// `worker_lock` guard acquired during reservation.
    pub(super) async fn run_sandbox_action(
        self: Arc<Self>,
        _guard: tokio::sync::OwnedMutexGuard<()>,
        op_id: u64,
        kind: OperationKind,
    ) {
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
        let (cfg, expected_existing, host_key, host) = self.prepare_start_inputs(&mgr)?;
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
        self.authenticate_and_enroll(&mgr, enroll).await?;
        self.patch_sandbox_enabled(&mgr, true).await
    }

    fn prepare_start_inputs(
        &self,
        mgr: &SandboxManager,
    ) -> Result<(SandboxConfig, Option<PublicKey>, DeviceKey, HostIdentity)> {
        if !mgr.is_supported() {
            bail!("sandbox is not supported on this host");
        }
        let (cfg, active) = {
            let s = self.sandbox.state.lock().unwrap();
            (s.config.clone(), s.active.clone())
        };
        if matches!(active.intent, Some(LifecycleIntent::Resetting { .. })) {
            bail!("previous sandbox disk reset did not finish; run Reset disk to complete recovery");
        }
        check_existing_disk_identity(&active, mgr.paths())?;
        let expected_existing = persisted_key(&active, mgr.paths())?;
        let host_key = self.identity.device_key().map_err(|why| anyhow::anyhow!("host key unavailable: {why}"))?;
        let host = HostIdentity {
            public_key: host_key.public().to_string(),
            host_name: self.identity.name().to_string(),
            linux_daemon_bin: None,
        };
        Ok((cfg, expected_existing, host_key, host))
    }

    async fn patch_sandbox_enabled(&self, mgr: &Arc<SandboxManager>, enabled: bool) -> Result<()> {
        let _cfg_guard = self.sandbox.config_lock.lock().await;
        let mut next = self.load_latest_config_for_mutation(mgr).await?;
        if next.enabled == enabled {
            return Ok(());
        }
        next.enabled = enabled;
        self.save_config_checked(mgr, next).await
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

    pub(super) async fn authenticate_and_enroll(
        &self,
        mgr: &Arc<SandboxManager>,
        req: EnrollRequest<'_>,
    ) -> Result<()> {
        let candidate = self.verify_candidate_key(req).await?;
        let active = mgr.active_state().map_err(anyhow::Error::from)?;
        if active.active_generation.unwrap_or(1) != req.generation {
            bail!("sandbox generation changed during authentication");
        }
        if matches!(active.intent, Some(LifecycleIntent::Resetting { .. })) {
            bail!("sandbox reset is pending; refusing to enroll");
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
        cleared.enrolled_public_key = Some(candidate.to_string());
        mgr.save_active_state(&cleared).map_err(anyhow::Error::from)?;
        let mut s = self.sandbox.state.lock().unwrap();
        s.authenticated = Some(AuthenticatedEndpoint {
            generation: req.generation,
            public_key: candidate,
            udp_addr: req.endpoint.udp_addr.clone(),
        });
        s.auth_failure = None;
        s.lifecycle_rev += 1;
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
        let save_err = self.patch_sandbox_enabled(&mgr, false).await.err();
        self.set_sandbox_progress(SandboxProgress::with_stage(ProgressStage::Stopping, "Stopping sandbox…"));
        let stop_mgr = mgr.clone();
        tokio::task::spawn_blocking(move || stop_mgr.stop()).await??;
        let mut s = self.sandbox.state.lock().unwrap();
        s.authenticated = None;
        s.auth_failure = None;
        s.auth_failed_endpoint = None;
        s.lifecycle_rev += 1;
        drop(s);
        if let Some(err) = save_err {
            bail!("sandbox stopped, but saving enabled=false failed: {err:#}");
        }
        Ok(())
    }

    async fn do_sandbox_restart(&self) -> Result<()> {
        self.do_sandbox_stop().await?;
        self.do_sandbox_start().await
    }

    async fn do_sandbox_reset(&self) -> Result<()> {
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        if !mgr.is_supported() {
            bail!("sandbox reset is not supported on this host");
        }
        let (generation, is_legacy, old_keys) = super::recovery::record_reset_intent(&mgr)?;
        self.set_sandbox_progress(SandboxProgress::with_stage(ProgressStage::Resetting, "Resetting sandbox disk…"));
        let stop_mgr = mgr.clone();
        tokio::task::spawn_blocking(move || stop_mgr.stop()).await??;
        for key in old_keys {
            self.forget_sandbox_machine(key, is_legacy).await?;
        }
        self.ensure_sandbox_unsealed()?;
        let wipe_mgr = mgr.clone();
        tokio::task::spawn_blocking(move || wipe_mgr.wipe_stopped_generation(generation)).await??;
        let _ = self.patch_sandbox_enabled(&mgr, false).await;
        let mut s = self.sandbox.state.lock().unwrap();
        s.authenticated = None;
        s.auth_failure = None;
        s.auth_failed_endpoint = None;
        s.lifecycle_rev += 1;
        Ok(())
    }

    async fn do_sandbox_repair(&self) -> Result<()> {
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        if !mgr.is_supported() {
            bail!("sandbox image repair is not supported on this host");
        }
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

    async fn finish_sandbox_operation(&self, mut outcome: OperationOutcome) {
        let mut persist_err = None;
        if let Ok(mgr) = self.sandbox_manager() {
            // `worker_lock` is held across this call, so handover cannot seal
            // until after durable completion is persisted here.
            if let Err(e) = persist_operation_outcome(&mgr, outcome.clone()).await {
                persist_err = Some(format!("could not persist sandbox operation outcome: {e:#}"));
            }
            self.refresh_sandbox_from(&mgr).await;
        }
        if let Some(err) = persist_err {
            outcome.ok = false;
            outcome.error = Some(err.clone());
            self.record_auth_failure(SandboxPhase::RecoveryRequired, err);
        }
        let mut s = self.sandbox.state.lock().unwrap();
        s.busy = false;
        s.progress = None;
        s.active.last_operation = Some(outcome);
        s.lifecycle_rev += 1;
        drop(s);
        self.sandbox.tell();
    }

    fn set_sandbox_progress(&self, progress: SandboxProgress) {
        self.sandbox.state.lock().unwrap().progress = Some(progress);
        self.sandbox.tell();
    }

    pub(super) fn record_auth_failure(&self, phase: SandboxPhase, detail: String) {
        let mut s = self.sandbox.state.lock().unwrap();
        s.authenticated = None;
        s.auth_failure = Some((phase.clone(), detail.clone()));
        s.live.phase = phase;
        s.live.detail = Some(detail);
        s.live.endpoint = None;
        s.lifecycle_rev += 1;
        drop(s);
        self.sandbox.tell();
    }
}

async fn persist_operation_outcome(mgr: &Arc<SandboxManager>, outcome: OperationOutcome) -> Result<()> {
    let m = mgr.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let mut active = m.active_state().map_err(anyhow::Error::from)?;
        active.active_operation = None;
        active.last_operation = Some(outcome);
        m.save_active_state(&active).map_err(anyhow::Error::from)
    })
    .await
    .map_err(anyhow::Error::from)
    .and_then(|r| r)
}

#[derive(Clone, Copy)]
pub(super) struct EnrollRequest<'a> {
    pub cfg: &'a SandboxConfig,
    pub host_key: &'a DeviceKey,
    pub endpoint: &'a SandboxEndpoint,
    pub expected_existing: Option<PublicKey>,
    pub generation: u64,
    pub allow_legacy_adoption: bool,
}
