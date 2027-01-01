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
        let mgr = self.sandbox_manager()?;
        self.run_config_tx(&mgr, move |d, m, existing| {
            d.not_handing_over()?;
            let next = convert::sandbox_config(incoming, &existing)?;
            let saved = commit_saved_sandbox_config(d, m, next, existing.mounts)?;
            Ok(Some((saved, ())))
        })
        .await?;
        Ok(ServerMsg::Sandbox { id, reply: Reply::State(Box::new(self.sandbox_snapshot())) })
    }

    pub(super) async fn handle_patch_config(
        &self,
        id: u64,
        patch: yori_proto::sandbox::ConfigPatch,
    ) -> Result<ServerMsg> {
        let mgr = self.sandbox_manager()?;
        self.run_config_tx(&mgr, move |d, m, existing| {
            d.not_handing_over()?;
            let next = convert::apply_config_patch(&existing, patch)?;
            d.sandbox.commit_disk_if_unsealed(|| m.save_config_scalars_only(&next).map_err(anyhow::Error::from))?;
            Ok(Some((next, ())))
        })
        .await?;
        Ok(ServerMsg::Sandbox { id, reply: Reply::State(Box::new(self.sandbox_snapshot())) })
    }

    pub(super) async fn handle_add_mount(
        &self,
        id: u64,
        host_path: String,
        expected_generation: Option<u64>,
    ) -> Result<ServerMsg> {
        let mgr = self.sandbox_manager()?;
        self.run_config_tx(&mgr, move |d, m, mut next| {
            d.not_handing_over()?;
            ensure_generation_for_mount(m, expected_generation)?;
            next.add_mount(PathBuf::from(host_path), m.paths())?;
            d.sandbox.commit_disk_if_unsealed(|| {
                ensure_generation_for_mount(m, expected_generation)?;
                m.save_config_scalars_only(&next).map_err(anyhow::Error::from)
            })?;
            Ok(Some((next, ())))
        })
        .await?;
        Ok(ServerMsg::Sandbox { id, reply: Reply::State(Box::new(self.sandbox_snapshot())) })
    }

    pub(super) async fn handle_remove_mount(
        &self,
        id: u64,
        guest_name: String,
        expected_host_path: Option<String>,
    ) -> Result<ServerMsg> {
        let mgr = self.sandbox_manager()?;
        let removed = self
            .run_config_tx(&mgr, move |d, m, mut next| {
                d.not_handing_over()?;
                let want = expected_host_path.as_deref().filter(|s| !s.is_empty());
                if !next.remove_mount_matching(&guest_name, want) {
                    return Ok(None);
                }
                d.sandbox.commit_disk_if_unsealed(|| m.save_config_scalars_only(&next).map_err(anyhow::Error::from))?;
                Ok(Some((next, ())))
            })
            .await?;
        if removed.is_none() {
            return Ok(ServerMsg::Refused { id, refusal: Refusal::NotFound });
        }
        Ok(ServerMsg::Sandbox { id, reply: Reply::State(Box::new(self.sandbox_snapshot())) })
    }

    pub(super) async fn run_config_tx<T: Send + 'static>(
        &self,
        mgr: &Arc<SandboxManager>,
        f: impl FnOnce(&Arc<Daemon>, &Arc<SandboxManager>, SandboxConfig) -> Result<Option<(SandboxConfig, T)>>
        + Send
        + 'static,
    ) -> Result<Option<T>> {
        let prepared = self.preflight_legacy_mounts_best_effort(mgr).await?;
        let cfg_guard = self.sandbox.config_lock.clone().lock_owned().await;
        let (m, me) = (mgr.clone(), self.me.clone());
        let out = tokio::task::spawn_blocking(move || {
            let _guard = cfg_guard;
            let d = ensure_unsealed_daemon(&me)?;
            let existing = d.sandbox.commit_disk_if_unsealed(|| {
                m.load_config_for_mutation_prepared(&prepared).map_err(anyhow::Error::from)
            })?;
            let Some((_saved, val)) = f(&d, &m, existing)? else {
                return Ok::<_, anyhow::Error>(None);
            };
            d.invalidate_config_rev();
            Ok(Some(val))
        })
        .await??;
        if out.is_some() {
            self.refresh_sandbox_from(mgr).await;
            self.sandbox.tell();
        }
        Ok(out)
    }

    pub(super) async fn load_latest_config_for_mutation(&self, mgr: &Arc<SandboxManager>) -> Result<SandboxConfig> {
        let prepared = self.preflight_legacy_mounts_strict(mgr).await?;
        self.load_latest_config_with_prepared(mgr, prepared).await
    }

    pub(super) async fn load_latest_config_with_prepared(
        &self,
        mgr: &Arc<SandboxManager>,
        prepared: yori_sandbox::PreparedLegacyMounts,
    ) -> Result<SandboxConfig> {
        let (m, me) = (mgr.clone(), self.me.clone());
        tokio::task::spawn_blocking(move || {
            let d = ensure_unsealed_daemon(&me)?;
            d.sandbox
                .commit_disk_if_unsealed(|| m.load_config_for_mutation_prepared(&prepared).map_err(anyhow::Error::from))
        })
        .await?
    }

    pub(super) async fn save_config_checked(&self, mgr: &Arc<SandboxManager>, next: SandboxConfig) -> Result<()> {
        self.validate_native_mounts_bounded(mgr, &next).await?;
        let (m, me) = (mgr.clone(), self.me.clone());
        tokio::task::spawn_blocking(move || -> Result<()> {
            let d = ensure_unsealed_daemon(&me)?;
            d.sandbox.commit_disk_if_unsealed(|| m.save_config_scalars_only(&next).map_err(anyhow::Error::from))
        })
        .await??;
        self.invalidate_config_rev();
        self.refresh_sandbox_from(mgr).await;
        self.sandbox.tell();
        Ok(())
    }

    fn invalidate_config_rev(&self) {
        self.sandbox.state.lock().unwrap().config_rev += 1;
    }

    pub(super) async fn patch_sandbox_enabled(&self, mgr: &Arc<SandboxManager>, enabled: bool) -> Result<()> {
        self.run_config_tx(mgr, move |d, m, mut next| {
            if next.enabled == enabled {
                return Ok(None);
            }
            next.enabled = enabled;
            // Toggle only `enabled` without revalidating unrelated mount paths that
            // may have changed while the VM was starting or stopping.
            d.sandbox.commit_disk_if_unsealed(|| m.save_config_scalars_only(&next).map_err(anyhow::Error::from))?;
            Ok(Some((next, ())))
        })
        .await?;
        Ok(())
    }
}

fn ensure_unsealed_daemon(me: &Weak<Daemon>) -> Result<Arc<Daemon>> {
    match me.upgrade() {
        Some(d) if !d.sandbox.is_sealed() => Ok(d),
        _ => Err(anyhow::anyhow!("the daemon is restarting; try again in a moment")),
    }
}

fn commit_saved_sandbox_config(
    d: &Arc<Daemon>,
    mgr: &Arc<SandboxManager>,
    mut next: SandboxConfig,
    prev_mounts: Vec<yori_sandbox::MountSpec>,
) -> Result<SandboxConfig> {
    let mounts_added = next.mounts.iter().any(|mnt| {
        !prev_mounts.iter().any(|prev| prev.host_path == mnt.host_path && prev.guest_name == mnt.guest_name)
    });
    if mounts_added {
        ensure_generation_for_mount(mgr, None)?;
    }
    next.pin_mounts_against(&prev_mounts, mgr.paths())?;
    d.sandbox.commit_disk_if_unsealed(|| {
        if mounts_added {
            ensure_generation_for_mount(mgr, None)?;
        }
        mgr.save_config_scalars_only(&next).map_err(anyhow::Error::from)
    })?;
    Ok(next)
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
