//! Config and mount RPC handlers serialized behind `sandbox.config_lock`.

use super::convert;
use crate::Daemon;
use anyhow::Result;
use std::path::PathBuf;
use std::sync::Arc;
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
        let mut next = self.load_latest_config_for_mutation(&mgr).await?;
        let m = mgr.clone();
        let me = self.me.clone();
        let saved = tokio::task::spawn_blocking(move || {
            if me.upgrade().is_none_or(|d| d.sandbox.is_sealed()) {
                return Err(anyhow::anyhow!("the daemon is restarting; try again in a moment"));
            }
            next.add_mount(PathBuf::from(host_path), m.paths())?;
            m.save_config(&next)?;
            Ok(next)
        })
        .await??;
        self.commit_saved_config(saved);
        self.refresh_sandbox_from(&mgr).await;
        self.sandbox.tell();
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
        let saved = tokio::task::spawn_blocking(move || {
            if me.upgrade().is_none_or(|d| d.sandbox.is_sealed()) {
                return Err(anyhow::anyhow!("the daemon is restarting; try again in a moment"));
            }
            m.save_config(&next)?;
            Ok(next)
        })
        .await??;
        self.commit_saved_config(saved);
        self.refresh_sandbox_from(mgr).await;
        self.sandbox.tell();
        Ok(())
    }

    pub(super) async fn save_config_scalars_checked(
        &self,
        mgr: &Arc<SandboxManager>,
        next: SandboxConfig,
    ) -> Result<()> {
        let m = mgr.clone();
        let me = self.me.clone();
        let saved = tokio::task::spawn_blocking(move || {
            if me.upgrade().is_none_or(|d| d.sandbox.is_sealed()) {
                return Err(anyhow::anyhow!("the daemon is restarting; try again in a moment"));
            }
            m.save_config_scalars_only(&next)?;
            Ok(next)
        })
        .await??;
        self.commit_saved_config(saved);
        self.refresh_sandbox_from(mgr).await;
        self.sandbox.tell();
        Ok(())
    }

    fn commit_saved_config(&self, cfg: SandboxConfig) {
        let mut s = self.sandbox.state.lock().unwrap();
        s.config = cfg;
        s.problems.clear();
        s.config_rev += 1;
    }
}
