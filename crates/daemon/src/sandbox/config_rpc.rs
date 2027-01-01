//! Config and mount RPC handlers serialized behind `sandbox.config_lock`.

use super::convert;
use crate::Daemon;
use anyhow::{Result, bail};
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use yori_proto::sandbox::Reply;
use yori_proto::{Refusal, ServerMsg};
use yori_sandbox::{ProgressStage, SandboxConfig, SandboxManager, SandboxProgress};

const PROGRESS_THROTTLE: Duration = Duration::from_millis(120);

impl Daemon {
    pub(super) async fn handle_save_config(&self, id: u64, incoming: yori_proto::sandbox::Config) -> Result<ServerMsg> {
        let _cfg_guard = self.sandbox.config_lock.lock().await;
        self.not_handing_over()?;
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        let existing = self.load_latest_config_for_mutation(&mgr).await?;
        let next = convert::sandbox_config(incoming, &existing)?;
        let (m, me, prev_mounts) = (mgr.clone(), self.me.clone(), existing.mounts);
        let saved =
            tokio::task::spawn_blocking(move || commit_saved_sandbox_config(&me, &m, next, prev_mounts)).await??;
        self.finish_saved_config(&mgr, saved).await;
        Ok(ServerMsg::Sandbox { id, reply: Reply::State(Box::new(self.sandbox_snapshot())) })
    }

    pub(super) async fn handle_patch_config(
        &self,
        id: u64,
        patch: yori_proto::sandbox::ConfigPatch,
    ) -> Result<ServerMsg> {
        let _cfg_guard = self.sandbox.config_lock.lock().await;
        self.not_handing_over()?;
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        let existing = self.load_latest_config_for_mutation(&mgr).await?;
        let next = convert::apply_config_patch(&existing, patch)?;
        self.save_config_scalars_checked(&mgr, next).await?;
        Ok(ServerMsg::Sandbox { id, reply: Reply::State(Box::new(self.sandbox_snapshot())) })
    }

    pub(super) async fn handle_add_mount(
        &self,
        id: u64,
        host_path: String,
        expected_generation: Option<u64>,
    ) -> Result<ServerMsg> {
        let _cfg_guard = self.sandbox.config_lock.lock().await;
        self.not_handing_over()?;
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        let next = self.load_latest_config_for_mutation(&mgr).await?;
        let m = mgr.clone();
        let me = self.me.clone();
        let saved = tokio::task::spawn_blocking(move || {
            let mut next = next;
            let d = ensure_unsealed_daemon(&me)?;
            ensure_generation_for_mount(&m, expected_generation)?;
            next.add_mount(PathBuf::from(host_path), m.paths())?;
            d.sandbox.commit_disk_if_unsealed(|| {
                ensure_generation_for_mount(&m, expected_generation)?;
                m.save_config_scalars_only(&next).map_err(anyhow::Error::from)
            })?;
            Ok::<_, anyhow::Error>(next)
        })
        .await??;
        self.finish_saved_config(&mgr, saved).await;
        Ok(ServerMsg::Sandbox { id, reply: Reply::State(Box::new(self.sandbox_snapshot())) })
    }

    pub(super) async fn handle_remove_mount(
        &self,
        id: u64,
        guest_name: String,
        expected_host_path: Option<String>,
    ) -> Result<ServerMsg> {
        let _cfg_guard = self.sandbox.config_lock.lock().await;
        self.not_handing_over()?;
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        let mut next = self.load_latest_config_for_mutation(&mgr).await?;
        let want = expected_host_path.as_deref().filter(|s| !s.is_empty());
        if !next.remove_mount_matching(&guest_name, want) {
            return Ok(ServerMsg::Refused { id, refusal: Refusal::NotFound });
        }
        self.save_config_scalars_checked(&mgr, next).await?;
        Ok(ServerMsg::Sandbox { id, reply: Reply::State(Box::new(self.sandbox_snapshot())) })
    }

    pub(super) async fn load_latest_config_for_mutation(&self, mgr: &Arc<SandboxManager>) -> Result<SandboxConfig> {
        let m = mgr.clone();
        let me = self.me.clone();
        tokio::task::spawn_blocking(move || {
            let d = ensure_unsealed_daemon(&me)?;
            d.sandbox.commit_disk_if_unsealed(|| m.load_config_for_mutation().map_err(anyhow::Error::from))
        })
        .await?
    }

    pub(super) async fn save_config_checked(&self, mgr: &Arc<SandboxManager>, next: SandboxConfig) -> Result<()> {
        let m = mgr.clone();
        let me = self.me.clone();
        let saved = tokio::task::spawn_blocking(move || validate_and_commit_config(&me, &m, next)).await??;
        self.finish_saved_config(mgr, saved).await;
        Ok(())
    }

    pub(super) async fn save_config_scalars_checked(
        &self,
        mgr: &Arc<SandboxManager>,
        next: SandboxConfig,
    ) -> Result<()> {
        let m = mgr.clone();
        let me = self.me.clone();
        let saved = tokio::task::spawn_blocking(move || -> Result<SandboxConfig> {
            let d = ensure_unsealed_daemon(&me)?;
            d.sandbox.commit_disk_if_unsealed(|| m.save_config_scalars_only(&next).map_err(anyhow::Error::from))?;
            Ok(next)
        })
        .await??;
        self.finish_saved_config(mgr, saved).await;
        Ok(())
    }

    async fn finish_saved_config(&self, mgr: &Arc<SandboxManager>, cfg: SandboxConfig) {
        self.commit_saved_config(cfg);
        self.refresh_sandbox_from(mgr).await;
        self.sandbox.tell();
    }

    fn commit_saved_config(&self, cfg: SandboxConfig) {
        let mut s = self.sandbox.state.lock().unwrap();
        if s.mount_problems_mounts != cfg.mounts {
            s.mount_problems.clear();
            s.mount_problems_mounts = cfg.mounts.clone();
        }
        s.config = cfg;
        s.problems.clear();
        s.config_rev += 1;
    }

    /// Wait up to 500 ms for the single coalesced mount diagnostics probe so
    /// one-shot status queries see current mount problems without ever piling
    /// up blocking tasks when a filesystem stalls.
    pub(super) async fn probe_mount_diagnostics_bounded(&self, mgr: Arc<SandboxManager>) {
        let mounts_snapshot = {
            let s = self.sandbox.state.lock().unwrap();
            if s.sealed || s.config.mounts.is_empty() {
                return;
            }
            s.config.mounts.clone()
        };
        let mut rx = self.sandbox.mount_probe_done.subscribe();
        self.spawn_mount_diagnostics_probe(mgr);
        let settled = tokio::time::timeout(std::time::Duration::from_millis(500), async {
            while !self.mount_probe_settled_for(&mounts_snapshot) {
                if rx.changed().await.is_err() {
                    break;
                }
            }
        })
        .await;
        if settled.is_err() {
            let mut s = self.sandbox.state.lock().unwrap();
            if s.config.mounts == mounts_snapshot && s.mount_problems.is_empty() {
                s.mount_problems = vec!["mount check timed out; verifying mounts in background".into()];
                s.mount_problems_mounts = mounts_snapshot;
            }
        }
    }

    fn mount_probe_settled_for(&self, mounts_snapshot: &[yori_sandbox::MountSpec]) -> bool {
        let s = self.sandbox.state.lock().unwrap();
        s.sealed
            || s.config.mounts != mounts_snapshot
            || (!s.mount_probe_in_flight && s.mount_problems_mounts == mounts_snapshot)
    }

    pub(super) fn spawn_mount_diagnostics_probe(&self, mgr: Arc<SandboxManager>) {
        let Some(me) = self.me.upgrade() else { return };
        {
            let mut s = self.sandbox.state.lock().unwrap();
            if s.config.mounts.is_empty() || s.sealed {
                return;
            }
            if s.mount_probe_in_flight {
                s.mount_probe_needs_rerun = true;
                return;
            }
            s.mount_probe_in_flight = true;
            s.mount_probe_needs_rerun = false;
        }
        tokio::spawn(async move {
            me.run_coalesced_mount_probe(mgr).await;
        });
    }

    async fn run_coalesced_mount_probe(&self, mgr: Arc<SandboxManager>) {
        loop {
            let (cfg, mounts_snapshot) = {
                let s = self.sandbox.state.lock().unwrap();
                if s.sealed || s.config.mounts.is_empty() {
                    break;
                }
                (s.config.clone(), s.config.mounts.clone())
            };
            let m = mgr.clone();
            let Some(mount_problems) = self.run_mount_probe_detached(move || m.validate_mounts_problems(&cfg)).await
            else {
                break;
            };
            let (changed, rerun) = self.apply_mount_probe_result(mounts_snapshot, mount_problems);
            self.sandbox.mount_probe_done.send_modify(|n| *n = n.wrapping_add(1));
            if changed {
                self.sandbox.tell();
            }
            if !rerun {
                return;
            }
        }
        let mut s = self.sandbox.state.lock().unwrap();
        s.mount_probe_in_flight = false;
        s.mount_probe_needs_rerun = false;
        drop(s);
        self.sandbox.mount_probe_done.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Run a read-only mount probe on a detached OS thread so a stalled
    /// disconnected filesystem can never block Tokio runtime shutdown.
    pub(super) async fn run_mount_probe_detached(
        &self,
        probe: impl FnOnce() -> Vec<String> + Send + 'static,
    ) -> Option<Vec<String>> {
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let spawn = std::thread::Builder::new().name("sandbox-mount-probe".into()).spawn(move || {
            let _ = tx.send(probe());
        });
        if spawn.is_err() {
            return None;
        }
        let mut changed = self.sandbox.changed.subscribe();
        while !self.sandbox.is_sealed() {
            tokio::select! {
                res = &mut rx => return res.ok(),
                step = changed.changed() => if step.is_err() { return None },
            }
        }
        None
    }

    fn apply_mount_probe_result(
        &self,
        checked_mounts: Vec<yori_sandbox::MountSpec>,
        mount_problems: Vec<String>,
    ) -> (bool, bool) {
        let mut s = self.sandbox.state.lock().unwrap();
        let mounts_changed = s.config.mounts != checked_mounts;
        let changed = if mounts_changed {
            false
        } else {
            let prev = std::mem::replace(&mut s.mount_problems, mount_problems);
            s.mount_problems_mounts = checked_mounts;
            prev != s.mount_problems
        };
        let rerun = !s.sealed && !s.config.mounts.is_empty() && (mounts_changed || s.mount_probe_needs_rerun);
        if rerun {
            s.mount_probe_needs_rerun = false;
        } else {
            s.mount_probe_in_flight = false;
        }
        (changed, rerun)
    }
    pub(super) async fn patch_sandbox_enabled(&self, mgr: &Arc<SandboxManager>, enabled: bool) -> Result<()> {
        let _cfg_guard = self.sandbox.config_lock.lock().await;
        let mut next = self.load_latest_config_for_mutation(mgr).await?;
        if next.enabled == enabled {
            return Ok(());
        }
        next.enabled = enabled;
        // Toggle only `enabled` without revalidating unrelated mount paths that
        // may have changed while the VM was starting or stopping.
        self.save_config_scalars_checked(mgr, next).await
    }
}

fn ensure_unsealed_daemon(me: &Weak<Daemon>) -> Result<Arc<Daemon>> {
    let Some(d) = me.upgrade() else {
        return Err(anyhow::anyhow!("the daemon is restarting; try again in a moment"));
    };
    if d.sandbox.is_sealed() {
        return Err(anyhow::anyhow!("the daemon is restarting; try again in a moment"));
    }
    Ok(d)
}

fn commit_saved_sandbox_config(
    me: &Weak<Daemon>,
    mgr: &Arc<SandboxManager>,
    mut next: SandboxConfig,
    prev_mounts: Vec<yori_sandbox::MountSpec>,
) -> Result<SandboxConfig> {
    let d = ensure_unsealed_daemon(me)?;
    let mounts_added = next.mounts.iter().any(|mnt| {
        !prev_mounts.iter().any(|prev| prev.host_path == mnt.host_path && prev.guest_name == mnt.guest_name)
    });
    if mounts_added {
        ensure_no_reset_in_progress(mgr)?;
    }
    next.pin_mounts_against(&prev_mounts, mgr.paths())?;
    d.sandbox.commit_disk_if_unsealed(|| {
        if mounts_added {
            ensure_no_reset_in_progress(mgr)?;
        }
        mgr.save_config_scalars_only(&next).map_err(anyhow::Error::from)
    })?;
    Ok(next)
}

fn ensure_no_reset_in_progress(mgr: &SandboxManager) -> Result<()> {
    let active = mgr.inspect_active_state()?;
    if matches!(active.intent, Some(yori_sandbox::LifecycleIntent::Resetting { .. })) {
        anyhow::bail!("sandbox reset is in progress; wait for reset to finish before mounting");
    }
    Ok(())
}

fn ensure_generation_for_mount(mgr: &SandboxManager, expected: Option<u64>) -> Result<()> {
    let active = mgr.inspect_active_state()?;
    if matches!(active.intent, Some(yori_sandbox::LifecycleIntent::Resetting { .. })) {
        anyhow::bail!("sandbox reset is in progress; wait for reset to finish before mounting");
    }
    if let Some(want) = expected
        && active.active_generation.unwrap_or(0) != want
    {
        anyhow::bail!("sandbox generation changed; refresh and retry mounting");
    }
    Ok(())
}

fn validate_and_commit_config(
    me: &Weak<Daemon>,
    mgr: &Arc<SandboxManager>,
    next: SandboxConfig,
) -> Result<SandboxConfig> {
    let d = ensure_unsealed_daemon(me)?;
    next.validate_pinned_mounts(mgr.paths())?;
    d.sandbox.commit_disk_if_unsealed(|| mgr.save_config_scalars_only(&next).map_err(anyhow::Error::from))?;
    Ok(next)
}

impl Daemon {
    pub(super) async fn do_sandbox_repair(&self) -> Result<()> {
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
}

pub(super) struct ProgressRelay {
    me: Weak<Daemon>,
    last_push: Instant,
    last_stage: Option<ProgressStage>,
}

impl ProgressRelay {
    pub(super) fn new(me: Weak<Daemon>) -> Self {
        Self { me, last_push: Instant::now() - PROGRESS_THROTTLE, last_stage: None }
    }

    pub(super) fn push(&mut self, progress: SandboxProgress) {
        let now = Instant::now();
        if self.last_stage != Some(progress.stage) || now.duration_since(self.last_push) >= PROGRESS_THROTTLE {
            self.last_stage = Some(progress.stage);
            self.last_push = now;
            if let Some(d) = self.me.upgrade() {
                d.set_sandbox_progress(progress);
            }
        }
    }
}
