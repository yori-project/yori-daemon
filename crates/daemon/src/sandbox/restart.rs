//! Sandbox restart orchestration: preflight base-image & host-key checks while
//! keeping `config_lock` held from final preflight through VM stop and launch.

use crate::Daemon;
use anyhow::{Result, bail};
use std::sync::Arc;
use yori_sandbox::{BaseImageLayout, SandboxConfig, SandboxManager};

impl Daemon {
    pub(super) async fn do_sandbox_restart(&self) -> Result<()> {
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        if !mgr.is_supported() {
            bail!("sandbox is not supported on this host");
        }
        let (preverified, cfg_guard) = self.prepare_restart_image(&mgr).await?;
        let _ = self.load_and_persist_start_config(&mgr).await?;
        self.stop_sandbox_vm(&mgr).await?;
        self.do_sandbox_start_with_guard(preverified, Some(cfg_guard)).await
    }

    async fn prepare_restart_image(
        &self,
        mgr: &Arc<SandboxManager>,
    ) -> Result<(Option<BaseImageLayout>, tokio::sync::OwnedMutexGuard<()>)> {
        let cfg = self.preflight_before_image_download(mgr).await?;
        let img = self.ensure_restart_image(mgr, cfg).await?;
        let (latest, cfg_guard) = self.preflight_and_lock_config(mgr).await?;
        if latest.resource_mode == yori_sandbox::ResourceMode::Auto
            && img.as_ref().is_some_and(|b| !yori_sandbox::image::base_image_supports_balloon_telemetry(&b.version))
        {
            drop(cfg_guard);
            let upgraded = self.ensure_restart_image(mgr, latest).await?;
            let (_, final_guard) = self.preflight_and_lock_config(mgr).await?;
            return Ok((upgraded, final_guard));
        }
        Ok((img, cfg_guard))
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
}
