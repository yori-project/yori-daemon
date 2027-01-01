//! Bounded startup legacy sandbox migration outside commit locks.
//!
//! Legacy v0.2.x `sandbox.toml` files may reference mounts on disconnected
//! network volumes. Mount validation therefore runs on a detached OS thread
//! with a bounded timeout before acquiring `config_lock` or `disk_commit_lock`,
//! so daemon initialization, `Stop`, status, and handover never stall.

use crate::Daemon;
use crate::log::log;
use anyhow::Result;
use std::sync::Arc;
use std::time::Duration;
use yori_sandbox::{ActiveState, MountSpec, SandboxManager};

const STARTUP_LEGACY_MOUNT_TIMEOUT: Duration = Duration::from_secs(2);

impl Daemon {
    pub(super) async fn load_or_migrate_startup_state(&self, mgr: &Arc<SandboxManager>) -> Result<ActiveState> {
        let pinned = self.preflight_startup_legacy_mounts(mgr, STARTUP_LEGACY_MOUNT_TIMEOUT).await;
        match pinned {
            Some(Ok(mounts)) => self.commit_startup_migration(mgr, mounts).await,
            Some(Err(err)) => {
                log!(self.config.log, "yori: sandbox migration deferred: {err:#}");
                self.inspect_active_state_blocking(mgr).await
            }
            None => {
                log!(
                    self.config.log,
                    "yori: sandbox migration deferred: legacy mount inspection timed out or daemon is restarting"
                );
                self.inspect_active_state_blocking(mgr).await
            }
        }
    }

    async fn preflight_startup_legacy_mounts(
        &self,
        mgr: &Arc<SandboxManager>,
        timeout: Duration,
    ) -> Option<Result<Vec<MountSpec>>> {
        let m = mgr.clone();
        let has_mounts = tokio::task::spawn_blocking(move || m.has_pending_legacy_mounts()).await.ok()?;
        if !has_mounts {
            return Some(Ok(Vec::new()));
        }
        let m = mgr.clone();
        self.run_detached_with_timeout("sandbox-legacy-mount-preflight", timeout, move || {
            m.prepare_pending_legacy_mounts().map_err(anyhow::Error::from)
        })
        .await
    }

    pub(super) async fn run_detached_with_timeout<T: Send + 'static>(
        &self,
        thread_name: &str,
        timeout: Duration,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let spawned = std::thread::Builder::new().name(thread_name.into()).spawn(move || {
            let _ = tx.send(work());
        });
        if spawned.is_err() {
            return None;
        }
        let mut changed = self.sandbox.changed.subscribe();
        tokio::time::timeout(timeout, async {
            while !self.sandbox.is_sealed() {
                tokio::select! {
                    res = &mut rx => return res.ok(),
                    step = changed.changed() => if step.is_err() { return None },
                }
            }
            None
        })
        .await
        .ok()
        .flatten()
    }

    async fn commit_startup_migration(&self, mgr: &Arc<SandboxManager>, pinned: Vec<MountSpec>) -> Result<ActiveState> {
        let _cfg_guard = self.sandbox.config_lock.lock().await;
        let (m, me) = (mgr.clone(), self.me.clone());
        let migrated = tokio::task::spawn_blocking(move || {
            let d = me.upgrade().ok_or_else(|| anyhow::anyhow!("daemon shutting down"))?;
            d.sandbox.commit_disk_if_unsealed(|| {
                m.active_state_with_pinned_legacy_mounts(&pinned).map_err(anyhow::Error::from)
            })
        })
        .await?;
        match migrated {
            Ok(a) => Ok(a),
            Err(err) => {
                log!(self.config.log, "yori: sandbox migration deferred: {err:#}");
                self.inspect_active_state_blocking(mgr).await
            }
        }
    }

    async fn inspect_active_state_blocking(&self, mgr: &Arc<SandboxManager>) -> Result<ActiveState> {
        let m = mgr.clone();
        tokio::task::spawn_blocking(move || m.inspect_active_state().map_err(anyhow::Error::from)).await?
    }
}
