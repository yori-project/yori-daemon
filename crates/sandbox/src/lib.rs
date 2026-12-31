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

    fn has_existing_disk_or_unknown(&self) -> bool {
        self.active_state().map_or(true, |active| has_existing_disk(&self.paths, Some(&active)))
    }

    /// Read `config.toml` and fail-closed network policy without canonicalizing
    /// configured mounts (never stalls startup or recovery on disconnected NFS).
    pub fn load_config_fast(&self) -> (SandboxConfig, Vec<String>) {
        let cfg_file = self.paths.config_file();
        let loaded = SandboxConfig::load_detailed(&cfg_file);
        let (mut cfg, mut problems) = (loaded.config, loaded.problems);
        if !loaded.has_network && self.has_existing_disk_or_unknown() {
            cfg.network = NetworkMode::Offline;
            let state = if cfg_file.is_file() { "omits network policy" } else { "is missing" };
            problems.push(format!("sandbox config.toml {state} for an existing disk; failing closed to offline"));
        }
        (cfg, problems)
    }

    /// Validate configured mounts independently of fast config loading.
    pub fn validate_mounts_problems(&self, cfg: &SandboxConfig) -> Vec<String> {
        cfg.mounts
            .iter()
            .filter_map(|m| {
                mounts::validate_mount(m, &self.paths).err().map(|e| format!("mount '{}': {e}", m.guest_name))
            })
            .collect()
    }

    /// Read `sandbox.toml` with mount validation diagnostics in `problems`.
    pub fn load_config(&self) -> (SandboxConfig, Vec<String>) {
        let (cfg, mut problems) = self.load_config_fast();
        problems.extend(self.validate_mounts_problems(&cfg));
        (cfg, problems)
    }

    /// Reload `config.toml` before a partial patch, failing closed to `Offline`
    /// if an existing disk (or unreadable metadata) omits an explicit network policy.
    pub fn load_config_for_mutation(&self) -> Result<SandboxConfig, SandboxError> {
        let (mut cfg, has_network) = SandboxConfig::load_strict_detailed(&self.paths.config_file())?
            .unwrap_or((SandboxConfig::default(), false));
        if !has_network && self.has_existing_disk_or_unknown() {
            cfg.network = NetworkMode::Offline;
        }
        Ok(cfg)
    }

    /// Validate and persist `config.toml` atomically with private permissions.
    pub fn save_config(&self, config: &SandboxConfig) -> Result<(), SandboxError> {
        config.validate(&self.paths)?;
        config.save(&self.paths.config_file())
    }

    /// Persist `config.toml` after validating scalar fields only (for mount cleanup).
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
    /// Check local startup prerequisites before downloading a base image.
    pub fn preflight_start(&self, config: &SandboxConfig) -> Result<(), SandboxError> {
        config.validate(&self.paths)?;
        self.provider.preflight_start(config)
    }

    /// Ensure the signed base image is present and verified locally.
    pub fn ensure_base_image_with_progress(
        &self,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<Option<BaseImageLayout>, SandboxError> {
        self.provider.ensure_base_image_with_progress(on_progress)
    }

    /// Start (or reconnect to) the sandbox VM while streaming live progress.
    pub fn start_with_progress(
        &self,
        config: &SandboxConfig,
        host: &HostIdentity,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<SandboxStatus, SandboxError> {
        config.validate(&self.paths)?;
        self.provider.start_with_progress(config, host, on_progress)
    }

    /// Start (or reconnect to) the sandbox VM reusing a pre-verified base image.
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

    /// Remove the confirmed stopped generation directory (or recover orphaned
    /// `gen-*` directories when `active.json` was lost) and clear reset state.
    pub fn wipe_stopped_generation(&self, expected_generation: Option<u64>) -> Result<SandboxStatus, SandboxError> {
        let _lock = macos_helper::acquire_instance_lock_in(&self.paths.instance_root())?;
        let mut state = match self.active_state() {
            Ok(s) => s,
            Err(SandboxError::RecoveryRequired(_)) if !self.paths.active_state_file().exists() => {
                if matches!(expected_generation, Some(g) if g > 0) {
                    return Err(SandboxError::Config(
                        "sandbox metadata disappeared before disk wipe; refresh and retry Reset disk".into(),
                    ));
                }
                return self.wipe_orphaned_generations();
            }
            Err(err) => return Err(err),
        };
        if matches!(expected_generation, Some(0) if state.active_generation.is_some())
            || matches!(expected_generation, Some(want) if want > 0 && state.active_generation != Some(want))
        {
            state.intent = None;
            state.save(&self.paths.active_state_file())?;
            return Err(SandboxError::Config(
                "sandbox generation changed before disk wipe; refresh and retry Reset disk".into(),
            ));
        }
        let max_gen = instance::find_existing_generations(&self.paths.instance_root()).last().copied().unwrap_or(0);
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
                orphan_only: true,
            }),
            ..ActiveState::default()
        };
        recovery.save(&self.paths.active_state_file())?;
        for gen_id in &gens {
            macos_runtime::remove_generation_files(&self.paths.generation_dir(*gen_id), false)?;
        }
        macos_runtime::clear_reset_state(&mut recovery);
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

    /// Clone a host project folder into the running sandbox's isolated disk.
    pub fn clone_project(
        &self,
        host_folder: &std::path::Path,
        project_name: Option<&str>,
        target: &CloneTarget,
    ) -> Result<CloneOutcome, SandboxError> {
        let (canonical, name) = config::validate_clone_source(host_folder, &self.paths, project_name)?;
        self.provider.clone_project(&canonical, &name, target)
    }

    /// Clone a host project folder, running `before_transfer` before transfer.
    pub fn clone_project_checked(
        &self,
        host_folder: &std::path::Path,
        project_name: Option<&str>,
        target: &CloneTarget,
        before_transfer: &CloneTransferCheck,
    ) -> Result<CloneOutcome, SandboxError> {
        let (canonical, name) = config::validate_clone_source(host_folder, &self.paths, project_name)?;
        self.provider.clone_project_checked(
            CloneRequest { host_folder: &canonical, project_name: &name, target },
            before_transfer,
        )
    }
}

pub(crate) use instance::has_existing_disk;
