//! Bounded legacy mount preflight outside daemon commit locks.
//!
//! Legacy v0.2.x `sandbox.toml` files may reference mounts on disconnected
//! network volumes. Mount validation therefore runs on a detached OS thread
//! with a bounded timeout before acquiring `config_lock` or `disk_commit_lock`,
//! so daemon initialization, `Stop`, mount removal, status, and handover never
//! stall.

use crate::Daemon;
use crate::log::log;
use anyhow::{Result, bail};
use std::sync::Arc;
use std::time::Duration;
use yori_sandbox::{ActiveState, LegacyMountPreflightMode, PreparedLegacyMounts, SandboxConfig, SandboxManager};

const LEGACY_MOUNT_PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(2);
const NATIVE_MOUNT_VALIDATION_TIMEOUT: Duration = Duration::from_secs(5);

impl Daemon {
    pub(super) async fn load_or_migrate_startup_state(&self, mgr: &Arc<SandboxManager>) -> Result<ActiveState> {
        let prepared = self
            .preflight_legacy_mounts_detached(mgr, LegacyMountPreflightMode::Strict, LEGACY_MOUNT_PREFLIGHT_TIMEOUT)
            .await;
        match prepared {
            Some(Ok(prep)) => self.commit_startup_migration(mgr, prep).await,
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

    /// Preflight legacy mounts outside commit locks for mutating config RPCs
    /// (Stop, mount removal, scalar patches, settings saves), pinning valid
    /// mounts and leaving broken or timed-out ones unpinned so repair succeeds.
    pub(super) async fn preflight_legacy_mounts_best_effort(
        &self,
        mgr: &Arc<SandboxManager>,
    ) -> Result<PreparedLegacyMounts> {
        self.preflight_legacy_mounts_best_effort_within(mgr, LEGACY_MOUNT_PREFLIGHT_TIMEOUT).await
    }

    pub(super) async fn preflight_legacy_mounts_best_effort_within(
        &self,
        mgr: &Arc<SandboxManager>,
        timeout: Duration,
    ) -> Result<PreparedLegacyMounts> {
        match self.preflight_legacy_mounts_detached(mgr, LegacyMountPreflightMode::BestEffort, timeout).await {
            Some(Ok(prep)) => Ok(prep),
            Some(Err(err)) => Err(err),
            None => {
                self.ensure_sandbox_unsealed()?;
                log!(
                    self.config.log,
                    "yori: legacy mount preflight timed out; preserving mounts unpinned until reapproved or removed"
                );
                Ok(PreparedLegacyMounts::unpinned_fallback())
            }
        }
    }

    /// Strict bounded preflight outside commit locks for Start and Restart.
    pub(super) async fn preflight_legacy_mounts_strict(
        &self,
        mgr: &Arc<SandboxManager>,
    ) -> Result<PreparedLegacyMounts> {
        match self
            .preflight_legacy_mounts_detached(mgr, LegacyMountPreflightMode::Strict, LEGACY_MOUNT_PREFLIGHT_TIMEOUT)
            .await
        {
            Some(Ok(prep)) => Ok(prep),
            Some(Err(err)) => Err(err),
            None => {
                self.ensure_sandbox_unsealed()?;
                bail!("timed out validating legacy sandbox mounts; remove inaccessible mounts and retry");
            }
        }
    }

    /// Validate both pending legacy mounts and already-configured native mounts
    /// on detached bounded threads BEFORE acquiring `config_lock` for Start/Restart.
    pub(super) async fn preflight_mounts_before_start_lock(
        &self,
        mgr: &Arc<SandboxManager>,
    ) -> Result<PreparedLegacyMounts> {
        let prepared = self.preflight_legacy_mounts_strict(mgr).await?;
        let m = mgr.clone();
        let preview =
            tokio::task::spawn_blocking(move || (!m.has_pending_legacy_mounts()).then(|| m.load_config_fast().0))
                .await?;
        if let Some(cfg) = preview {
            self.validate_native_mounts_bounded(mgr, &cfg).await?;
        }
        Ok(prepared)
    }

    /// Validate native pinned mounts on a detached thread with a bounded timeout
    /// and immediate handover/seal cancellation so a dead NFS volume never stalls
    /// Start, Restart, Stop, or daemon handover.
    pub(super) async fn validate_native_mounts_bounded(
        &self,
        mgr: &Arc<SandboxManager>,
        cfg: &SandboxConfig,
    ) -> Result<()> {
        if cfg.mounts.is_empty() {
            return Ok(());
        }
        let (paths, mounts) = (mgr.paths().clone(), cfg.mounts.clone());
        match self
            .run_detached_with_timeout("sandbox-mount-validate", NATIVE_MOUNT_VALIDATION_TIMEOUT, move || {
                yori_sandbox::mounts::validate_pinned_mounts(&mounts, &paths).map_err(anyhow::Error::from)
            })
            .await
        {
            Some(res) => res,
            None => {
                self.ensure_sandbox_unsealed()?;
                bail!("timed out validating sandbox mounts; remove inaccessible mounts and retry");
            }
        }
    }

    /// Run `SandboxManager::preflight_start` with a bounded detached wait so a
    /// late-stalling network filesystem cannot hold `config_lock` or `worker_lock`
    /// indefinitely.
    pub(super) async fn preflight_start_bounded(&self, mgr: &Arc<SandboxManager>, cfg: &SandboxConfig) -> Result<()> {
        self.preflight_start_within(mgr, cfg, NATIVE_MOUNT_VALIDATION_TIMEOUT).await
    }

    pub(super) async fn preflight_start_within(
        &self,
        mgr: &Arc<SandboxManager>,
        cfg: &SandboxConfig,
        timeout: Duration,
    ) -> Result<()> {
        let (m, check_cfg) = (mgr.clone(), cfg.clone());
        match self
            .run_detached_with_timeout("sandbox-preflight-start", timeout, move || {
                m.preflight_start(&check_cfg).map_err(anyhow::Error::from)
            })
            .await
        {
            Some(res) => res,
            None => {
                self.ensure_sandbox_unsealed()?;
                bail!("timed out during sandbox startup preflight; remove inaccessible mounts and retry");
            }
        }
    }

    async fn preflight_legacy_mounts_detached(
        &self,
        mgr: &Arc<SandboxManager>,
        mode: LegacyMountPreflightMode,
        timeout: Duration,
    ) -> Option<Result<PreparedLegacyMounts>> {
        let m = mgr.clone();
        let has_mounts = tokio::task::spawn_blocking(move || m.has_pending_legacy_mounts()).await.ok()?;
        if !has_mounts {
            return Some(Ok(PreparedLegacyMounts::empty(mode)));
        }
        let m = mgr.clone();
        self.run_detached_with_timeout("sandbox-legacy-mount-preflight", timeout, move || {
            m.prepare_pending_legacy_mounts(mode).map_err(anyhow::Error::from)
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

    async fn commit_startup_migration(
        &self,
        mgr: &Arc<SandboxManager>,
        prepared: PreparedLegacyMounts,
    ) -> Result<ActiveState> {
        let _cfg_guard = self.sandbox.config_lock.lock().await;
        let (m, me) = (mgr.clone(), self.me.clone());
        let migrated = tokio::task::spawn_blocking(move || {
            let d = me.upgrade().ok_or_else(|| anyhow::anyhow!("daemon shutting down"))?;
            d.sandbox.commit_disk_if_unsealed(|| {
                m.active_state_with_prepared_legacy_mounts(&prepared).map_err(anyhow::Error::from)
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
