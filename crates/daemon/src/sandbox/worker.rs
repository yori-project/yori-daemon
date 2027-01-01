//! Background sandbox lifecycle execution, QUIC proof-of-possession, and intent recovery.

use super::config_rpc::ProgressRelay;
use super::op_state::{ActionScope, OutcomePersist};
use super::reset_state::{persist_operation_outcome, persist_operation_reservation};
use super::trust::{EnrollRequest, check_existing_disk_identity, persisted_key};
use crate::Daemon;
use anyhow::{Context as _, Result, bail};
use std::sync::Arc;
use yori_net::{DeviceKey, PublicKey};
use yori_sandbox::{
    BaseImageLayout, HostIdentity, LifecycleIntent, OperationKind, OperationOutcome, ProgressStage, SandboxConfig,
    SandboxManager, SandboxPhase, SandboxProgress, SandboxStatus, StartRequest,
};

impl Daemon {
    pub(super) async fn reserve_and_persist_operation(
        &self,
        mgr: &Arc<SandboxManager>,
        kind: OperationKind,
        scope: ActionScope,
    ) -> Result<u64> {
        scope.validate_for(kind)?;
        let min_op_id = self.next_operation_id_unchecked()?;
        if kind == OperationKind::ResetDisk {
            self.preflight_reset_for_reservation(mgr, scope).await?;
        }
        let (op_id, committed) = {
            let _cfg_guard = self.sandbox.config_lock.lock().await;
            persist_operation_reservation(mgr, self.me.clone(), min_op_id, kind, scope).await?
        };
        let mut s = self.sandbox.state.lock().unwrap();
        s.next_op_id = op_id.saturating_add(1);
        s.busy = true;
        s.active_reset_scope = (kind == OperationKind::ResetDisk).then_some(scope);
        s.active_reset_reservation = (kind == OperationKind::ResetDisk).then(|| yori_sandbox::ExpectedResetWipe {
            active_generation: Some(committed.active_generation.unwrap_or(0)),
            active_target: Some(yori_sandbox::ResetActiveTarget::from_state(&committed)),
            operation_id: Some(op_id),
            expected_intent: Some(committed.intent.clone()),
        });
        s.auth_failure = None;
        s.auth_failed_endpoint = None;
        s.active = committed;
        s.bump_lifecycle();
        Ok(op_id)
    }

    fn next_operation_id_unchecked(&self) -> Result<u64> {
        let s = self.sandbox.state.lock().unwrap();
        if s.busy {
            bail!("a sandbox operation is already in progress");
        }
        let next = s.next_op_id.max(s.active.next_operation_id).max(1);
        if next == u64::MAX {
            bail!("sandbox operation counter is exhausted; run Reset disk to recover");
        }
        Ok(next)
    }

    /// Execute a queued sandbox lifecycle operation while holding the
    /// `worker_lock` guard acquired during reservation.
    pub(super) async fn run_sandbox_action(
        self: Arc<Self>,
        _guard: tokio::sync::OwnedMutexGuard<()>,
        op_id: u64,
        kind: OperationKind,
        scope: ActionScope,
    ) {
        let result = match kind {
            OperationKind::Start => self.do_sandbox_start_with_guard(None, None).await,
            OperationKind::Stop => self.do_sandbox_stop().await,
            OperationKind::Restart => self.do_sandbox_restart().await,
            OperationKind::ResetDisk => self.do_sandbox_reset(op_id, scope).await,
            OperationKind::RepairImage => self.do_sandbox_repair().await,
        };
        let (ok, error) = match result {
            Ok(()) => (true, None),
            Err(e) => (false, Some(format!("{e:#}"))),
        };
        self.finish_sandbox_operation(OperationOutcome { id: op_id, action: kind, ok, error }).await;
    }

    pub(super) async fn do_sandbox_start_with_guard(
        &self,
        preverified: Option<BaseImageLayout>,
        cfg_guard: Option<tokio::sync::OwnedMutexGuard<()>>,
    ) -> Result<()> {
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        if !mgr.is_supported() {
            bail!("sandbox is not supported on this host");
        }
        let (preverified_image, cfg_guard) = match cfg_guard {
            Some(g) => (preverified, g),
            None => {
                let img = self.resolve_start_image(&mgr, preverified).await?;
                (img, self.sandbox.config_lock.clone().lock_owned().await)
            }
        };
        let cfg = self.load_and_persist_start_config(&mgr).await?;
        let (expected_existing, host_key, host) = self.prepare_start_inputs(&mgr).await?;
        self.set_sandbox_progress(SandboxProgress::with_stage(ProgressStage::Booting, "Starting sandbox…"));
        let status = self
            .run_start_blocking(mgr.clone(), StartLaunchInput { cfg: cfg.clone(), host, preverified_image }, cfg_guard)
            .await?;
        let spawned_new = status.spawned_new;
        let ctx = StartEnrollContext { cfg: &cfg, host_key: &host_key, expected_existing };
        if let Err(err) = self.verify_and_enroll_started(&mgr, ctx, status).await {
            return Err(self.stop_newly_spawned_on_error(&mgr, spawned_new, err).await);
        }
        if let Err(err) = self.patch_sandbox_enabled(&mgr, true).await {
            bail!("sandbox started, but saving enabled=true failed: {err:#}");
        }
        Ok(())
    }

    async fn resolve_start_image(
        &self,
        mgr: &Arc<SandboxManager>,
        preverified: Option<BaseImageLayout>,
    ) -> Result<Option<BaseImageLayout>> {
        let live_mgr = mgr.clone();
        if tokio::task::spawn_blocking(move || live_mgr.has_live_supervisor()).await? {
            return Ok(None);
        }
        if preverified.is_some() {
            return Ok(preverified);
        }
        let cfg = self.preflight_before_image_download(mgr).await?;
        self.ensure_base_image_blocking(mgr.clone(), cfg).await
    }

    pub(super) async fn load_and_persist_start_config(&self, mgr: &Arc<SandboxManager>) -> Result<SandboxConfig> {
        let cfg = self.load_latest_config_for_mutation(mgr).await?;
        let p = mgr.paths().config_file();
        if !cfg.enabled || !p.is_file() || matches!(SandboxConfig::load_strict_detailed(&p), Ok(Some((_, false)))) {
            self.save_config_checked(mgr, cfg.clone()).await?;
        } else {
            self.sandbox.set_state(|s| s.config = cfg.clone());
        }
        Ok(cfg)
    }

    pub(super) async fn preflight_and_lock_config(
        &self,
        mgr: &Arc<SandboxManager>,
    ) -> Result<(SandboxConfig, tokio::sync::OwnedMutexGuard<()>)> {
        let prepared = self.preflight_legacy_mounts_strict(mgr).await?;
        let cfg_guard = self.sandbox.config_lock.clone().lock_owned().await;
        let cfg = self.load_latest_config_with_prepared(mgr, prepared).await?;
        let _ = self.prepare_start_inputs(mgr).await?;
        let (m, check_cfg) = (mgr.clone(), cfg.clone());
        tokio::task::spawn_blocking(move || m.preflight_start(&check_cfg).map_err(anyhow::Error::from)).await??;
        Ok((cfg, cfg_guard))
    }

    pub(super) async fn preflight_before_image_download(&self, mgr: &Arc<SandboxManager>) -> Result<SandboxConfig> {
        Ok(self.preflight_and_lock_config(mgr).await?.0)
    }

    async fn verify_and_enroll_started(
        &self,
        mgr: &Arc<SandboxManager>,
        ctx: StartEnrollContext<'_>,
        status: SandboxStatus,
    ) -> Result<()> {
        let endpoint = status.endpoint.context("sandbox booted without reporting an endpoint")?;
        let m = mgr.clone();
        let latest =
            tokio::task::spawn_blocking(move || m.inspect_active_state().map_err(anyhow::Error::from)).await??;
        let generation = latest.active_generation.unwrap_or(1);
        let progress =
            SandboxProgress::with_stage(ProgressStage::Authenticating, "Verifying sandbox identity over QUIC…");
        self.set_sandbox_progress(progress);
        let enroll = EnrollRequest {
            cfg: ctx.cfg,
            host_key: ctx.host_key,
            endpoint: &endpoint,
            expected_existing: ctx.expected_existing,
            generation,
            allow_legacy_adoption: latest.legacy_dir.is_some(),
        };
        if let Err(err) = self.authenticate_and_enroll(mgr, enroll).await {
            let msg = format!("{err:#}");
            let ep_key = super::observer::endpoint_auth_key(generation, &endpoint);
            if super::conflict::is_permanent_identity_conflict(&msg) {
                self.record_auth_failure_for(SandboxPhase::IdentityMismatch, msg, Some(ep_key));
            } else {
                self.invalidate_sandbox_auth();
            }
            return Err(err);
        }
        Ok(())
    }

    async fn stop_newly_spawned_on_error(
        &self,
        mgr: &Arc<SandboxManager>,
        spawned_new: bool,
        err: anyhow::Error,
    ) -> anyhow::Error {
        if !spawned_new {
            return err;
        }
        let stop_mgr = mgr.clone();
        match tokio::task::spawn_blocking(move || stop_mgr.stop()).await {
            Ok(Ok(_)) => err,
            Ok(Err(stop_err)) => anyhow::anyhow!("{err:#}; additionally failed to stop unverified VM: {stop_err}"),
            Err(join_err) => anyhow::anyhow!("{err:#}; additionally stop task failed: {join_err}"),
        }
    }

    async fn prepare_start_inputs(
        &self,
        mgr: &Arc<SandboxManager>,
    ) -> Result<(Option<PublicKey>, DeviceKey, HostIdentity)> {
        if !mgr.is_supported() {
            bail!("sandbox is not supported on this host");
        }
        let m = mgr.clone();
        let active =
            tokio::task::spawn_blocking(move || m.inspect_active_state().map_err(anyhow::Error::from)).await??;
        self.sandbox.set_state(|s| s.active = active.clone());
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
        Ok((expected_existing, host_key, host))
    }

    pub(super) async fn ensure_base_image_blocking(
        &self,
        mgr: Arc<SandboxManager>,
        cfg: SandboxConfig,
    ) -> Result<Option<BaseImageLayout>> {
        let me = self.me.clone();
        tokio::task::spawn_blocking(move || {
            if me.upgrade().is_none_or(|d| d.sandbox.is_sealed()) {
                return Err(anyhow::anyhow!("the daemon is restarting; try again in a moment"));
            }
            let mut relay = ProgressRelay::new(me);
            mgr.ensure_base_image_for_config(&cfg, &mut |p| relay.push(p)).map_err(anyhow::Error::from)
        })
        .await?
    }

    async fn run_start_blocking(
        &self,
        mgr: Arc<SandboxManager>,
        input: StartLaunchInput,
        cfg_guard: tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<SandboxStatus> {
        let me = self.me.clone();
        tokio::task::spawn_blocking(move || {
            let mut cfg_guard = Some(cfg_guard);
            if me.upgrade().is_none_or(|d| d.sandbox.is_sealed()) {
                return Err(anyhow::anyhow!("the daemon is restarting; try again in a moment"));
            }
            let mut relay = ProgressRelay::new(me);
            let req =
                StartRequest { config: &input.cfg, host: &input.host, base_image: input.preverified_image.as_ref() };
            mgr.start_prepared_with_progress(req, &mut |progress| {
                // Release `config_lock` as soon as `launch.json` has been written
                // and `yori-vm` spawned so concurrent config edits aren't blocked
                // across the 60s boot wait.
                if progress.stage == ProgressStage::Authenticating {
                    cfg_guard.take();
                }
                relay.push(progress);
            })
            .map_err(anyhow::Error::from)
        })
        .await?
    }

    pub(super) async fn stop_sandbox_vm(&self, mgr: &Arc<SandboxManager>) -> Result<()> {
        self.set_sandbox_progress(SandboxProgress::with_stage(ProgressStage::Stopping, "Stopping sandbox…"));
        let stop_mgr = mgr.clone();
        let stopped = tokio::task::spawn_blocking(move || stop_mgr.stop()).await??;
        {
            let mut s = self.sandbox.state.lock().unwrap();
            (s.live, s.live_policy, s.authenticated, s.verified, s.auth_failure, s.auth_failed_endpoint) =
                (stopped, None, None, None, None, None);
            s.bump_lifecycle();
        }
        self.sandbox.tell();
        Ok(())
    }

    async fn do_sandbox_stop(&self) -> Result<()> {
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        if !mgr.is_supported() {
            bail!("sandbox is not supported on this host");
        }
        self.stop_sandbox_vm(&mgr).await?;
        if let Err(err) = self.patch_sandbox_enabled(&mgr, false).await {
            bail!("sandbox stopped, but saving enabled=false failed: {err:#}");
        }
        Ok(())
    }

    pub(super) async fn finish_sandbox_operation(&self, outcome: OperationOutcome) {
        let mut persist_err = None;
        let mut superseded = false;
        if let Ok(mgr) = self.sandbox_manager() {
            // `worker_lock` stays held here so handover cannot seal before durable completion.
            match persist_operation_outcome(&mgr, self.me.clone(), outcome.clone()).await {
                Ok(OutcomePersist::Committed) => self.clear_persist_failure(),
                Ok(OutcomePersist::Superseded) => superseded = true,
                Err(e) => persist_err = Some(format!("could not persist sandbox operation outcome: {e:#}")),
            }
            if !superseded && !self.sandbox.is_sealed() {
                self.refresh_sandbox_from(&mgr).await;
            }
        }
        self.apply_finished_operation_state(outcome, persist_err, superseded);
        if superseded
            && !self.sandbox.is_sealed()
            && let Ok(mgr) = self.sandbox_manager()
        {
            self.refresh_sandbox_from(&mgr).await;
        }
        self.sandbox.tell();
        self.ensure_supervisor_observer();
    }
    fn clear_persist_failure(&self) {
        let mut s = self.sandbox.state.lock().unwrap();
        if let Some(prev) = s.persist_failure.take()
            && s.auth_failure.as_ref().is_some_and(|(p, m)| *p == SandboxPhase::RecoveryRequired && *m == prev)
        {
            s.auth_failure = None;
        }
    }

    fn apply_finished_operation_state(
        &self,
        mut outcome: OperationOutcome,
        persist_err: Option<String>,
        superseded: bool,
    ) {
        let mut s = self.sandbox.state.lock().unwrap();
        (s.busy, s.active_reset_scope, s.active_reset_reservation, s.progress) = (false, None, None, None);
        if !superseded {
            if let Some(err) = persist_err {
                (outcome.ok, outcome.error) = (false, Some(err.clone()));
                s.persist_failure = Some(err.clone());
                (s.authenticated, s.verified, s.auth_failure) =
                    (None, None, Some((SandboxPhase::RecoveryRequired, err.clone())));
                if let Some(ep) = s.live.endpoint.as_ref() {
                    s.live_policy = Some(yori_sandbox::SandboxLivePolicy::from_endpoint(ep));
                }
                (s.live.phase, s.live.detail, s.live.endpoint) = (SandboxPhase::RecoveryRequired, Some(err), None);
            } else {
                s.persist_failure = None;
            }
            s.active.active_operation = None;
            s.active.last_operation = Some(outcome);
        }
        s.bump_lifecycle();
    }

    pub(super) fn set_sandbox_progress(&self, progress: SandboxProgress) {
        self.sandbox.set_state(|s| {
            let can_start = s.live.phase != SandboxPhase::Running
                && !matches!(s.active.active_operation, Some((_, OperationKind::RepairImage)));
            let next_phase = match progress.stage {
                ProgressStage::Stopping | ProgressStage::Resetting => Some(SandboxPhase::Stopping),
                ProgressStage::Authenticating if can_start => Some(SandboxPhase::Authenticating),
                ProgressStage::Cloning => None,
                _ if can_start => Some(SandboxPhase::Starting),
                _ => None,
            };
            if let Some(phase) = next_phase {
                (s.live.phase, s.live.endpoint) = (phase, None);
            }
            s.progress = Some(progress);
        });
        self.sandbox.tell();
    }
}

struct StartLaunchInput {
    cfg: SandboxConfig,
    host: HostIdentity,
    preverified_image: Option<BaseImageLayout>,
}
struct StartEnrollContext<'a> {
    cfg: &'a SandboxConfig,
    host_key: &'a DeviceKey,
    expected_existing: Option<PublicKey>,
}
