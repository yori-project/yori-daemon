//! Background sandbox lifecycle execution, QUIC proof-of-possession, and intent recovery.

use super::config_rpc::ProgressRelay;
use super::op_state::ActionScope;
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
        let op_id = self.next_operation_id_unchecked()?;
        if kind == OperationKind::ResetDisk {
            self.preflight_reset_for_reservation(mgr, scope).await?;
        }
        let committed = {
            let _cfg_guard = self.sandbox.config_lock.lock().await;
            persist_operation_reservation(mgr, self.me.clone(), op_id, kind, scope).await?
        };
        let mut s = self.sandbox.state.lock().unwrap();
        s.next_op_id = op_id.saturating_add(1);
        s.busy = true;
        s.active_reset_scope = (kind == OperationKind::ResetDisk).then_some(scope);
        s.auth_failure = None;
        s.auth_failed_endpoint = None;
        s.active = committed;
        s.lifecycle_rev += 1;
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
            OperationKind::Start => self.do_sandbox_start_with_image(None).await,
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

    async fn do_sandbox_start_with_image(&self, preverified: Option<BaseImageLayout>) -> Result<()> {
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        if !mgr.is_supported() {
            bail!("sandbox is not supported on this host");
        }
        let preverified_image = self.resolve_start_image(&mgr, preverified).await?;
        let cfg_guard = self.sandbox.config_lock.clone().lock_owned().await;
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

    async fn load_and_persist_start_config(&self, mgr: &Arc<SandboxManager>) -> Result<SandboxConfig> {
        let cfg = self.load_latest_config_for_mutation(mgr).await?;
        let needs_persist = !mgr.paths().config_file().is_file()
            || matches!(SandboxConfig::load_strict_detailed(&mgr.paths().config_file()), Ok(Some((_, false))));
        if needs_persist {
            self.save_config_checked(mgr, cfg.clone()).await?;
        } else {
            self.sandbox.state.lock().unwrap().config = cfg.clone();
        }
        Ok(cfg)
    }

    async fn preflight_before_image_download(&self, mgr: &Arc<SandboxManager>) -> Result<SandboxConfig> {
        let _cfg_guard = self.sandbox.config_lock.lock().await;
        let cfg = self.load_latest_config_for_mutation(mgr).await?;
        let _ = self.prepare_start_inputs(mgr).await?;
        let (m, check_cfg) = (mgr.clone(), cfg.clone());
        tokio::task::spawn_blocking(move || m.preflight_start(&check_cfg).map_err(anyhow::Error::from)).await??;
        Ok(cfg)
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
            if err.to_string().contains("guest key changed from persisted identity") {
                self.record_auth_failure(SandboxPhase::IdentityMismatch, format!("{err:#}"));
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
        self.sandbox.state.lock().unwrap().active = active.clone();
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

    async fn ensure_base_image_blocking(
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

    async fn do_sandbox_stop(&self) -> Result<()> {
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        if !mgr.is_supported() {
            bail!("sandbox is not supported on this host");
        }
        self.set_sandbox_progress(SandboxProgress::with_stage(ProgressStage::Stopping, "Stopping sandbox…"));
        let stop_mgr = mgr.clone();
        let stopped = tokio::task::spawn_blocking(move || stop_mgr.stop()).await??;
        {
            let mut s = self.sandbox.state.lock().unwrap();
            (s.live, s.authenticated, s.verified, s.auth_failure, s.auth_failed_endpoint) =
                (stopped, None, None, None, None);
            s.lifecycle_rev += 1;
        }
        self.sandbox.tell();
        if let Err(err) = self.patch_sandbox_enabled(&mgr, false).await {
            bail!("sandbox stopped, but saving enabled=false failed: {err:#}");
        }
        Ok(())
    }

    pub(super) async fn do_sandbox_restart(&self) -> Result<()> {
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        if !mgr.is_supported() {
            bail!("sandbox is not supported on this host");
        }
        let preverified = self.prepare_restart_image(&mgr).await?;
        self.do_sandbox_stop().await?;
        self.do_sandbox_start_with_image(preverified).await
    }

    async fn prepare_restart_image(&self, mgr: &Arc<SandboxManager>) -> Result<Option<BaseImageLayout>> {
        let cfg = self.preflight_before_image_download(mgr).await?;
        let img = self.ensure_restart_image(mgr, cfg).await?;
        let latest = self.preflight_before_image_download(mgr).await?;
        if latest.resource_mode == yori_sandbox::ResourceMode::Auto
            && img.as_ref().is_some_and(|b| !yori_sandbox::image::base_image_supports_balloon_telemetry(&b.version))
        {
            let upgraded = self.ensure_restart_image(mgr, latest).await?;
            let _ = self.preflight_before_image_download(mgr).await?;
            return Ok(upgraded);
        }
        Ok(img)
    }

    async fn ensure_restart_image(
        &self,
        mgr: &Arc<SandboxManager>,
        cfg: SandboxConfig,
    ) -> Result<Option<BaseImageLayout>> {
        let img = self.ensure_base_image_blocking(mgr.clone(), cfg).await?;
        self.check_restart_host_key_compat(mgr, img.as_ref()).await?;
        Ok(img)
    }

    async fn check_restart_host_key_compat(
        &self,
        mgr: &Arc<SandboxManager>,
        image: Option<&BaseImageLayout>,
    ) -> Result<()> {
        let Some(image) = image else { return Ok(()) };
        let host_key = self.identity.device_key().map_err(|why| anyhow::anyhow!("host key unavailable: {why}"))?;
        let (m, host_pub, version) = (mgr.clone(), host_key.public().to_string(), image.version.clone());
        tokio::task::spawn_blocking(move || -> Result<()> {
            let active = m.inspect_active_state()?;
            if let Some(dir) = active.active_dir(m.paths()) {
                yori_sandbox::image::validate_launch_paths_readonly(&dir, None)?;
                yori_sandbox::image::check_image_supports_host_key(&dir, &host_pub, &version)?;
            }
            Ok(())
        })
        .await?
    }

    async fn finish_sandbox_operation(&self, mut outcome: OperationOutcome) {
        let mut persist_err = None;
        if let Ok(mgr) = self.sandbox_manager() {
            // `worker_lock` stays held here so handover cannot seal before durable completion.
            if let Err(e) = persist_operation_outcome(&mgr, self.me.clone(), outcome.clone()).await {
                persist_err = Some(format!("could not persist sandbox operation outcome: {e:#}"));
            }
            if !self.sandbox.is_sealed() {
                self.refresh_sandbox_from(&mgr).await;
            }
        }
        let mut s = self.sandbox.state.lock().unwrap();
        if let Some(err) = persist_err {
            (outcome.ok, outcome.error) = (false, Some(err.clone()));
            s.persist_failure = Some(err.clone());
            (s.authenticated, s.auth_failure) = (None, Some((SandboxPhase::RecoveryRequired, err.clone())));
            (s.live.phase, s.live.detail, s.live.endpoint) = (SandboxPhase::RecoveryRequired, Some(err), None);
        } else {
            s.persist_failure = None;
        }
        (s.busy, s.active_reset_scope, s.progress, s.active.active_operation) = (false, None, None, None);
        s.active.last_operation = Some(outcome);
        s.lifecycle_rev += 1;
        drop(s);
        self.sandbox.tell();
        self.ensure_supervisor_observer();
    }

    pub(super) fn set_sandbox_progress(&self, progress: SandboxProgress) {
        let mut s = self.sandbox.state.lock().unwrap();
        let not_running = s.live.phase != SandboxPhase::Running;
        let next_phase = match progress.stage {
            ProgressStage::Stopping | ProgressStage::Resetting => Some(SandboxPhase::Stopping),
            ProgressStage::Authenticating if not_running => Some(SandboxPhase::Authenticating),
            ProgressStage::Cloning => None,
            _ if not_running => Some(SandboxPhase::Starting),
            _ => None,
        };
        if let Some(phase) = next_phase {
            (s.live.phase, s.live.endpoint) = (phase, None);
        }
        s.progress = Some(progress);
        drop(s);
        self.sandbox.tell();
    }

    pub(super) fn record_auth_failure(&self, phase: SandboxPhase, detail: String) {
        let mut s = self.sandbox.state.lock().unwrap();
        (s.authenticated, s.auth_failure) = (None, Some((phase.clone(), detail.clone())));
        (s.live.phase, s.live.detail, s.live.endpoint) = (phase, Some(detail), None);
        s.lifecycle_rev += 1;
        drop(s);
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
