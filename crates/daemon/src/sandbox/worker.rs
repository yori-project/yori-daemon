//! Background sandbox lifecycle execution, proof-of-possession QUIC
//! verification, collision-checked `trust.json` enrollment, and startup intent
//! recovery.

use super::recovery::ProgressRelay;
use super::reset_state::{
    commit_reset_intent, persist_operation_outcome, persist_operation_reservation, plan_reset_intent,
    reset_completed_outcome,
};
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
        expected_generation: Option<u64>,
    ) -> Result<u64> {
        let op_id = self.next_operation_id_unchecked()?;
        if kind == OperationKind::ResetDisk {
            self.preflight_reset_for_reservation(mgr, expected_generation).await?;
        }
        persist_operation_reservation(mgr, self.me.clone(), op_id, kind, expected_generation).await?;
        let mut s = self.sandbox.state.lock().unwrap();
        s.next_op_id = op_id + 1;
        s.busy = true;
        s.auth_failure = None;
        s.auth_failed_endpoint = None;
        s.active.active_operation = Some((op_id, kind));
        s.active.next_operation_id = s.active.next_operation_id.max(op_id + 1);
        s.lifecycle_rev += 1;
        Ok(op_id)
    }

    fn next_operation_id_unchecked(&self) -> Result<u64> {
        let s = self.sandbox.state.lock().unwrap();
        if s.busy {
            bail!("a sandbox operation is already in progress");
        }
        Ok(s.next_op_id.max(s.active.next_operation_id).max(1))
    }

    /// Execute a queued sandbox lifecycle operation while holding the
    /// `worker_lock` guard acquired during reservation.
    pub(super) async fn run_sandbox_action(
        self: Arc<Self>,
        _guard: tokio::sync::OwnedMutexGuard<()>,
        op_id: u64,
        kind: OperationKind,
        expected_generation: Option<u64>,
    ) {
        let result = match kind {
            OperationKind::Start => self.do_sandbox_start().await,
            OperationKind::Stop => self.do_sandbox_stop().await,
            OperationKind::Restart => self.do_sandbox_restart().await,
            OperationKind::ResetDisk => self.do_sandbox_reset(op_id, expected_generation).await,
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
        if !mgr.is_supported() {
            bail!("sandbox is not supported on this host");
        }
        let live_mgr = mgr.clone();
        let has_live = tokio::task::spawn_blocking(move || live_mgr.has_live_supervisor()).await?;
        let preverified_image = if has_live {
            None
        } else {
            self.preflight_before_image_download(&mgr).await?;
            self.ensure_base_image_blocking(mgr.clone()).await?
        };
        let cfg_guard = self.sandbox.config_lock.clone().lock_owned().await;
        let cfg = self.load_latest_config_for_mutation(&mgr).await?;
        let needs_persist = !mgr.paths().config_file().is_file()
            || matches!(SandboxConfig::load_strict_detailed(&mgr.paths().config_file()), Ok(Some((_, false))));
        if needs_persist {
            self.save_config_checked(&mgr, cfg.clone()).await?;
        } else {
            self.sandbox.state.lock().unwrap().config = cfg.clone();
        }
        let (expected_existing, host_key, host) = self.prepare_start_inputs(&mgr).await?;
        self.set_sandbox_progress(SandboxProgress::with_stage(ProgressStage::Booting, "Starting sandbox…"));
        let start_input = StartLaunchInput { cfg: cfg.clone(), host, preverified_image };
        let status = self.run_start_blocking(mgr.clone(), start_input, cfg_guard).await?;
        let spawned_new = status.spawned_new;
        let ctx = StartEnrollContext { cfg: &cfg, host_key: &host_key, expected_existing };
        if let Err(err) = self.verify_and_enroll_started(&mgr, ctx, status).await {
            return Err(self.stop_newly_spawned_on_error(&mgr, spawned_new, err).await);
        }
        self.patch_sandbox_enabled(&mgr, true).await
    }

    async fn preflight_before_image_download(&self, mgr: &Arc<SandboxManager>) -> Result<()> {
        let _cfg_guard = self.sandbox.config_lock.lock().await;
        let cfg = self.load_latest_config_for_mutation(mgr).await?;
        let _ = self.prepare_start_inputs(mgr).await?;
        let m = mgr.clone();
        tokio::task::spawn_blocking(move || m.preflight_start(&cfg).map_err(anyhow::Error::from)).await?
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
        self.set_sandbox_progress(SandboxProgress::with_stage(
            ProgressStage::Authenticating,
            "Verifying sandbox identity over QUIC…",
        ));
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

    async fn ensure_base_image_blocking(&self, mgr: Arc<SandboxManager>) -> Result<Option<BaseImageLayout>> {
        let me = self.me.clone();
        tokio::task::spawn_blocking(move || {
            if me.upgrade().is_none_or(|d| d.sandbox.is_sealed()) {
                return Err(anyhow::anyhow!("the daemon is restarting; try again in a moment"));
            }
            let mut relay = ProgressRelay::new(me);
            mgr.ensure_base_image_with_progress(&mut |p| relay.push(p)).map_err(anyhow::Error::from)
        })
        .await?
    }

    pub(super) async fn patch_sandbox_enabled(&self, mgr: &Arc<SandboxManager>, enabled: bool) -> Result<()> {
        let _cfg_guard = self.sandbox.config_lock.lock().await;
        let mut next = self.load_latest_config_for_mutation(mgr).await?;
        if next.enabled == enabled {
            return Ok(());
        }
        next.enabled = enabled;
        if enabled {
            self.save_config_checked(mgr, next).await
        } else {
            self.save_config_scalars_checked(mgr, next).await
        }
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

    async fn do_sandbox_restart(&self) -> Result<()> {
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        if !mgr.is_supported() {
            bail!("sandbox is not supported on this host");
        }
        self.preflight_before_image_download(&mgr).await?;
        self.do_sandbox_stop().await?;
        self.do_sandbox_start().await
    }

    async fn do_sandbox_reset(&self, op_id: u64, expected_generation: Option<u64>) -> Result<()> {
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        if !mgr.is_supported() {
            bail!("sandbox reset is not supported on this host");
        }
        let plan = plan_reset_intent(&mgr, expected_generation)?;
        self.ensure_no_host_grants_for_reset(&plan.keys).await?;
        self.sandbox.commit_disk_if_unsealed(|| commit_reset_intent(&mgr, &plan))?;
        self.set_sandbox_progress(SandboxProgress::with_stage(ProgressStage::Resetting, "Resetting sandbox disk…"));
        let stop_mgr = mgr.clone();
        tokio::task::spawn_blocking(move || stop_mgr.stop()).await??;
        for key in plan.keys {
            self.forget_sandbox_machine(key, plan.is_legacy).await?;
        }
        let save_err = self.patch_sandbox_enabled(&mgr, false).await.err();
        self.ensure_sandbox_unsealed()?;
        let outcome = reset_completed_outcome(op_id, save_err.as_ref());
        let (wipe_mgr, expected) = (mgr.clone(), Some(plan.generation.unwrap_or(0)));
        tokio::task::spawn_blocking(move || wipe_mgr.wipe_stopped_generation_with_outcome(expected, Some(outcome)))
            .await??;
        let mut s = self.sandbox.state.lock().unwrap();
        (s.authenticated, s.auth_failure, s.auth_failed_endpoint) = (None, None, None);
        s.lifecycle_rev += 1;
        drop(s);
        if let Some(err) = save_err {
            bail!("sandbox disk reset, but saving enabled=false failed: {err:#}");
        }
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
            let mut relay = ProgressRelay::new(me);
            mgr.repair_base_image_with_progress(&mut |p| relay.push(p)).map_err(anyhow::Error::from)
        })
        .await??;
        Ok(())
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
        if let Some(err) = persist_err {
            (outcome.ok, outcome.error) = (false, Some(err.clone()));
            self.record_auth_failure(SandboxPhase::RecoveryRequired, err);
        }
        let mut s = self.sandbox.state.lock().unwrap();
        (s.busy, s.progress, s.active.active_operation) = (false, None, None);
        s.active.last_operation = Some(outcome);
        s.lifecycle_rev += 1;
        drop(s);
        self.sandbox.tell();
        self.ensure_supervisor_observer();
    }

    pub(super) fn set_sandbox_progress(&self, progress: SandboxProgress) {
        let mut s = self.sandbox.state.lock().unwrap();
        let next_phase = match progress.stage {
            ProgressStage::Stopping | ProgressStage::Resetting => Some(SandboxPhase::Stopping),
            ProgressStage::Authenticating if s.live.phase != SandboxPhase::Running => {
                Some(SandboxPhase::Authenticating)
            }
            ProgressStage::Cloning => None,
            _ if s.live.phase != SandboxPhase::Running => Some(SandboxPhase::Starting),
            _ => None,
        };
        if let Some(phase) = next_phase {
            s.live.phase = phase;
            s.live.endpoint = None;
        }
        s.progress = Some(progress);
        drop(s);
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
