//! Cross-platform sandbox machine API and platform VM recipes.
//!
//! Each host operating system implements [`SandboxProvider`] through its own
//! recipe (Apple `Virtualization.framework` on macOS; Linux KVM and Windows
//! follow behind the same interface). `yori-daemon` owns [`SandboxManager`]
//! and exposes sandbox lifecycle over `m1/sandbox.proto`.

mod clone_pack;
pub mod config;
pub mod download;
pub mod identity;
pub mod image;
pub mod instance;
pub mod linux;
pub mod macos;
pub mod macos_helper;
mod macos_runtime;
pub mod mounts;
pub mod paths;
pub mod protocol;
pub mod provider;
pub mod resources;
pub mod windows;

pub use config::{
    DEFAULT_CPUS, DEFAULT_DISK_GIB, DEFAULT_MEMORY_MIB, DEFAULT_SANDBOX_NAME, HostVisibility,
    LEGACY_SANDBOX_CONFIG_FILE, MountSpec, NetworkMode, SANDBOX_CONFIG_FILE, SandboxConfig, SandboxPaths,
};
pub use identity::{
    IdentityLoad, PersistedSandboxIdentity, derive_key_fingerprint, load_persisted_identity_at, parse_public_key,
    save_persisted_identity_at,
};
pub use image::{BaseImageLayout, ImageManifest, ImageStatus};
pub use instance::{
    ACTIVE_STATE_SCHEMA, ActiveState, InstanceFormat, LifecycleIntent, OperationKind, OperationOutcome,
    ensure_migrated_state,
};
pub use provider::{
    CloneOutcome, CloneRequest, CloneTarget, CloneTransferCheck, HostIdentity, ProgressStage, RecipeKind,
    SandboxEndpoint, SandboxError, SandboxPhase, SandboxProgress, SandboxProvider, SandboxStatus, StartRequest,
};
pub use resources::{EffectiveResources, HostResources, ResourceMode, detect_host_resources, resolve_resources};

/// Return the [`RecipeKind`] for the current host OS.
pub fn host_recipe() -> RecipeKind {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        RecipeKind::MacOsVirtualization
    }
    #[cfg(all(target_os = "macos", not(target_arch = "aarch64")))]
    {
        RecipeKind::Unsupported("Apple Silicon (arm64) is required for Mac Sandbox")
    }
    #[cfg(target_os = "linux")]
    {
        RecipeKind::LinuxKvm
    }
    #[cfg(target_os = "windows")]
    {
        RecipeKind::WindowsWsl
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        RecipeKind::Unsupported("sandbox machines are not supported on this operating system")
    }
}

/// Construct the platform-appropriate [`SandboxProvider`] for the current host.
pub fn host_provider(paths: SandboxPaths) -> Box<dyn SandboxProvider> {
    host_provider_with_cancel(paths, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)))
}

fn host_provider_with_cancel(
    paths: SandboxPaths,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Box<dyn SandboxProvider> {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Box::new(macos::MacOsVirtualizationProvider::with_cancelled(paths, cancelled))
    }
    #[cfg(all(target_os = "macos", not(target_arch = "aarch64")))]
    {
        let _ = (paths, cancelled);
        Box::new(linux::UnsupportedProvider::new(RecipeKind::Unsupported(
            "Apple Silicon (arm64) is required for Mac Sandbox",
        )))
    }
    #[cfg(target_os = "linux")]
    {
        let _ = cancelled;
        Box::new(linux::LinuxSandboxProvider::new(paths))
    }
    #[cfg(target_os = "windows")]
    {
        let _ = cancelled;
        Box::new(windows::WindowsSandboxProvider::new(paths))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = (paths, cancelled);
        Box::new(linux::UnsupportedProvider::new(host_recipe()))
    }
}

/// High-level facade coordinating config persistence, durable generations, and
/// a [`SandboxProvider`].
pub struct SandboxManager {
    paths: SandboxPaths,
    provider: Box<dyn SandboxProvider>,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl SandboxManager {
    /// Build a manager backed by the current host's recipe.
    pub fn for_host(paths: SandboxPaths) -> Self {
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let provider = host_provider_with_cancel(paths.clone(), cancelled.clone());
        Self { paths, provider, cancelled }
    }

    /// Build a manager backed by a custom [`SandboxProvider`] (for tests).
    pub fn with_provider(paths: SandboxPaths, provider: Box<dyn SandboxProvider>) -> Self {
        Self { paths, provider, cancelled: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)) }
    }

    /// Signal any in-flight blocking download or launch to abort promptly.
    pub fn cancel_in_flight(&self) {
        self.cancelled.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Clear cancellation if a handover was refused and the daemon continues.
    pub fn reset_cancellation(&self) {
        self.cancelled.store(false, std::sync::atomic::Ordering::SeqCst);
    }

    /// Read the persisted public key for one specific generation, if valid.
    pub fn generation_public_key(&self, gen_id: u64) -> Option<String> {
        let id_path = self.paths.generation_dir(gen_id).join("identity.json");
        match load_persisted_identity_at(&id_path) {
            IdentityLoad::Valid(id) => Some(id.public_key),
            IdentityLoad::Missing | IdentityLoad::Corrupt(_) => None,
        }
    }

    /// Collect any persisted public keys found inside orphaned `gen-*`
    /// directories so recovery reset can retire their `trust.json` entries.
    pub fn orphaned_generation_keys(&self) -> Vec<String> {
        instance::find_existing_generations(&self.paths.instance_root())
            .into_iter()
            .filter_map(|gen_id| self.generation_public_key(gen_id))
            .collect()
    }

    /// The recipe backing this manager.
    pub fn recipe(&self) -> RecipeKind {
        self.provider.recipe()
    }

    /// Whether this host recipe is implemented and ready to run VMs.
    pub fn is_supported(&self) -> bool {
        self.provider.is_supported()
    }

    /// Sandbox host directories.
    pub fn paths(&self) -> &SandboxPaths {
        &self.paths
    }

    /// Load (or adopt/migrate from legacy v0.2.x) the durable instance state.
    pub fn active_state(&self) -> Result<ActiveState, SandboxError> {
        ensure_migrated_state(&self.paths, macos_helper::is_vm_lock_held_in)
    }

    /// Persist updated durable instance state (`active.json`).
    pub fn save_active_state(&self, state: &ActiveState) -> Result<(), SandboxError> {
        state.save(&self.paths.active_state_file())
    }

    /// Load `config.toml` (migrating legacy `sandbox.toml` if needed) and
    /// surface mount/resource validation diagnostics in `problems`. If an
    /// existing sandbox disk is present while `config.toml` is missing, fail
    /// closed to `NetworkMode::Offline` so an offline sandbox never silently
    /// regains networking.
    pub fn load_config(&self) -> (SandboxConfig, Vec<String>) {
        let active = self.active_state().ok();
        let cfg_file = self.paths.config_file();
        let loaded = SandboxConfig::load_detailed(&cfg_file);
        let (mut cfg, mut problems) = (loaded.config, loaded.problems);
        if !loaded.has_network && has_existing_disk(&self.paths, active.as_ref()) {
            cfg.network = NetworkMode::Offline;
            let msg = if cfg_file.is_file() {
                "sandbox config.toml omits network policy for an existing disk; failing closed to offline"
            } else {
                "sandbox config.toml is missing for an existing disk; failing closed to offline"
            };
            problems.push(msg.into());
        }
        for mount in &cfg.mounts {
            if let Err(err) = mounts::validate_mount(mount, &self.paths) {
                problems.push(format!("mount '{}': {err}", mount.guest_name));
            }
        }
        (cfg, problems)
    }

    /// Reload the latest saved `config.toml` before applying a partial patch,
    /// refusing to overwrite unreadable or malformed settings, and failing
    /// closed to `Offline` if an existing disk lacks an explicit network policy.
    pub fn load_config_for_mutation(&self) -> Result<SandboxConfig, SandboxError> {
        let active = self.active_state().ok();
        let disk_exists = has_existing_disk(&self.paths, active.as_ref());
        match SandboxConfig::load_strict_detailed(&self.paths.config_file())? {
            Some((mut cfg, has_network)) => {
                if !has_network && disk_exists {
                    cfg.network = NetworkMode::Offline;
                }
                Ok(cfg)
            }
            None => {
                let mut cfg = SandboxConfig::default();
                if disk_exists {
                    cfg.network = NetworkMode::Offline;
                }
                Ok(cfg)
            }
        }
    }

    /// Validate and persist `config.toml` atomically with private permissions.
    pub fn save_config(&self, config: &SandboxConfig) -> Result<(), SandboxError> {
        config.validate(&self.paths)?;
        config.save(&self.paths.config_file())
    }

    /// Persist `config.toml` after validating scalar fields only (used when
    /// removing stale/inaccessible mounts so unrelated offline paths don't block cleanup).
    pub fn save_config_scalars_only(&self, config: &SandboxConfig) -> Result<(), SandboxError> {
        config.validate_scalars()?;
        config.save(&self.paths.config_file())
    }

    /// Query the current live sandbox status without starting anything.
    pub fn status(&self) -> SandboxStatus {
        self.provider.status()
    }

    /// True when an active supervisor is already running or holding `vm.lock`.
    pub fn has_live_supervisor(&self) -> bool {
        self.provider.has_live_supervisor()
    }

    /// Ensure the signed base image is present and verified locally without
    /// holding config locks during potentially slow network downloads.
    pub fn ensure_base_image_with_progress(
        &self,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<Option<BaseImageLayout>, SandboxError> {
        self.provider.ensure_base_image_with_progress(on_progress)
    }

    /// Start (or reconnect to an already-running) sandbox VM while streaming
    /// live progress updates.
    pub fn start_with_progress(
        &self,
        config: &SandboxConfig,
        host: &HostIdentity,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<SandboxStatus, SandboxError> {
        config.validate(&self.paths)?;
        self.provider.start_with_progress(config, host, on_progress)
    }

    /// Start (or reconnect to) the sandbox VM reusing an optional pre-verified base image.
    pub fn start_prepared_with_progress(
        &self,
        req: StartRequest<'_>,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<SandboxStatus, SandboxError> {
        req.config.validate(&self.paths)?;
        self.provider.start_prepared_with_progress(req, on_progress)
    }

    /// Gracefully stop the running sandbox VM.
    pub fn stop(&self) -> Result<SandboxStatus, SandboxError> {
        self.provider.stop()
    }

    /// Stop the VM and wipe its mutable disk back to a fresh base-image clone.
    pub fn reset(&self) -> Result<SandboxStatus, SandboxError> {
        self.provider.reset()
    }

    /// Remove the active generation directory (if `expected_generation` matches)
    /// and clear `active_generation` + `intent` after the VM is stopped and its
    /// trust entry has already been forgotten. Also recovers orphaned `gen-*`
    /// directories when `active.json` was lost.
    pub fn wipe_stopped_generation(&self, expected_generation: Option<u64>) -> Result<SandboxStatus, SandboxError> {
        let _lock = macos_helper::acquire_instance_lock_in(&self.paths.instance_root())?;
        let mut state = match self.active_state() {
            Ok(s) => s,
            Err(SandboxError::RecoveryRequired(_)) if !self.paths.active_state_file().exists() => {
                return self.wipe_orphaned_generations();
            }
            Err(err) => return Err(err),
        };
        if let Some(want) = expected_generation
            && state.active_generation != Some(want)
        {
            state.intent = None;
            state.save(&self.paths.active_state_file())?;
            return Ok(self.status());
        }
        let gens = instance::find_existing_generations(&self.paths.instance_root());
        let max_gen = gens.last().copied().unwrap_or(0);
        // Persist the high-water generation counter BEFORE deleting any dir so
        // a mid-reset crash can never reuse an earlier generation number.
        let floor = max_gen.saturating_add(1).max(1);
        if state.next_generation < floor {
            state.next_generation = floor;
            state.save(&self.paths.active_state_file())?;
        }
        if let Some(dir) = state.active_dir(&self.paths) {
            macos_runtime::remove_generation_files(&dir, state.legacy_dir.is_some())?;
        }
        if let Some(LifecycleIntent::Resetting { sweep_generations, .. }) = &state.intent {
            for &gen_id in sweep_generations {
                macos_runtime::remove_generation_files(&self.paths.generation_dir(gen_id), false)?;
            }
        }
        macos_runtime::clear_reset_state(&mut state);
        state.save(&self.paths.active_state_file())?;
        Ok(self.status())
    }

    fn wipe_orphaned_generations(&self) -> Result<SandboxStatus, SandboxError> {
        let gens = instance::find_existing_generations(&self.paths.instance_root());
        let max_gen = gens.last().copied();
        let primary_key = max_gen.and_then(|g| self.generation_public_key(g));
        let extra_public_keys = self
            .orphaned_generation_keys()
            .into_iter()
            .filter(|k| primary_key.as_deref() != Some(k.as_str()))
            .collect();
        let mut recovery = ActiveState {
            next_generation: max_gen.unwrap_or(0).saturating_add(1).max(1),
            active_generation: max_gen,
            intent: max_gen.map(|g| LifecycleIntent::Resetting {
                generation: g,
                public_key: primary_key,
                extra_public_keys,
                sweep_generations: gens.clone(),
            }),
            ..ActiveState::default()
        };
        recovery.save(&self.paths.active_state_file())?;
        for gen_id in &gens {
            macos_runtime::remove_generation_files(&self.paths.generation_dir(*gen_id), false)?;
        }
        recovery.active_generation = None;
        recovery.intent = None;
        recovery.save(&self.paths.active_state_file())?;
        Ok(self.status())
    }

    /// Re-download and verify the signed base image without touching `disk.img`.
    pub fn repair_base_image_with_progress(
        &self,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<SandboxStatus, SandboxError> {
        self.provider.repair_base_image_with_progress(on_progress)
    }

    /// Clone a host project folder into the running sandbox's isolated disk,
    /// bound to the daemon-authenticated `target` endpoint.
    pub fn clone_project(
        &self,
        host_folder: &std::path::Path,
        project_name: Option<&str>,
        target: &CloneTarget,
    ) -> Result<CloneOutcome, SandboxError> {
        let (canonical, name) = config::validate_clone_source(host_folder, &self.paths, project_name)?;
        self.provider.clone_project(&canonical, &name, target)
    }

    /// Clone a host project folder, running `before_transfer` right before the
    /// staged archive is handed to the running guest.
    pub fn clone_project_checked(
        &self,
        host_folder: &std::path::Path,
        project_name: Option<&str>,
        target: &CloneTarget,
        before_transfer: &CloneTransferCheck,
    ) -> Result<CloneOutcome, SandboxError> {
        let (canonical, name) = config::validate_clone_source(host_folder, &self.paths, project_name)?;
        let req = CloneRequest { host_folder: &canonical, project_name: &name, target };
        self.provider.clone_project_checked(req, before_transfer)
    }
}

pub(crate) use instance::has_existing_disk;
