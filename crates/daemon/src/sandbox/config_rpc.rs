//! Config and mount RPC handlers serialized behind `sandbox.config_lock`.

use super::convert;
use crate::Daemon;
use anyhow::Result;
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use yori_proto::sandbox::Reply;
use yori_proto::{Refusal, ServerMsg};
use yori_sandbox::{SandboxConfig, SandboxManager};

impl Daemon {
    pub(super) async fn handle_save_config(&self, id: u64, incoming: yori_proto::sandbox::Config) -> Result<ServerMsg> {
        let _cfg_guard = self.sandbox.config_lock.lock().await;
        self.not_handing_over()?;
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        let existing = self.sandbox.state.lock().unwrap().config.clone();
        let next = convert::sandbox_config(incoming, &existing)?;
        self.save_config_checked(&mgr, next).await?;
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
        self.save_config_checked(&mgr, next).await?;
        Ok(ServerMsg::Sandbox { id, reply: Reply::State(Box::new(self.sandbox_snapshot())) })
    }

    pub(super) async fn handle_add_mount(&self, id: u64, host_path: String) -> Result<ServerMsg> {
        let _cfg_guard = self.sandbox.config_lock.lock().await;
        self.not_handing_over()?;
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        let next = self.load_latest_config_for_mutation(&mgr).await?;
        let m = mgr.clone();
        let me = self.me.clone();
        let saved = tokio::task::spawn_blocking(move || {
            let mut next = next;
            ensure_unsealed_daemon(&me)?;
            next.add_mount(PathBuf::from(host_path), m.paths())?;
            validate_and_commit_config(&me, &m, next)
        })
        .await??;
        self.finish_saved_config(&mgr, saved).await;
        Ok(ServerMsg::Sandbox { id, reply: Reply::State(Box::new(self.sandbox_snapshot())) })
    }

    pub(super) async fn handle_remove_mount(&self, id: u64, guest_name: String) -> Result<ServerMsg> {
        let _cfg_guard = self.sandbox.config_lock.lock().await;
        self.not_handing_over()?;
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        let mut next = self.load_latest_config_for_mutation(&mgr).await?;
        if !next.remove_mount(&guest_name) {
            return Ok(ServerMsg::Refused { id, refusal: Refusal::NotFound });
        }
        self.save_config_scalars_checked(&mgr, next).await?;
        Ok(ServerMsg::Sandbox { id, reply: Reply::State(Box::new(self.sandbox_snapshot())) })
    }

    pub(super) async fn load_latest_config_for_mutation(&self, mgr: &Arc<SandboxManager>) -> Result<SandboxConfig> {
        let m = mgr.clone();
        tokio::task::spawn_blocking(move || m.load_config_for_mutation().map_err(anyhow::Error::from)).await?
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
        s.config = cfg;
        s.problems.clear();
        s.config_rev += 1;
    }

    pub(super) fn spawn_mount_diagnostics_probe(&self, mgr: Arc<SandboxManager>, config_rev: u64, cfg: SandboxConfig) {
        let Some(me) = self.me.upgrade() else { return };
        tokio::spawn(async move {
            let Ok(mount_problems) = tokio::task::spawn_blocking(move || mgr.validate_mounts_problems(&cfg)).await
            else {
                return;
            };
            if mount_problems.is_empty() {
                return;
            }
            let changed = {
                let mut s = me.sandbox.state.lock().unwrap();
                if s.config_rev != config_rev {
                    false
                } else {
                    let before = s.problems.clone();
                    for p in mount_problems {
                        if !s.problems.contains(&p) {
                            s.problems.push(p);
                        }
                    }
                    s.problems != before
                }
            };
            if changed {
                me.sandbox.tell();
            }
        });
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

fn validate_and_commit_config(
    me: &Weak<Daemon>,
    mgr: &Arc<SandboxManager>,
    next: SandboxConfig,
) -> Result<SandboxConfig> {
    let d = ensure_unsealed_daemon(me)?;
    next.validate(mgr.paths())?;
    d.sandbox.commit_disk_if_unsealed(|| mgr.save_config_scalars_only(&next).map_err(anyhow::Error::from))?;
    Ok(next)
}
