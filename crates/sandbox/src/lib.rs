//! Cross-platform sandbox machine API and platform VM recipes.
//!
//! Each host operating system implements [`SandboxProvider`] through its own
//! recipe (Apple `Virtualization.framework` on macOS; Linux KVM and Windows
//! follow behind the same interface). `yori-daemon` owns [`SandboxManager`]
//! and exposes sandbox lifecycle over `m1/sandbox.proto`.

mod clone_fs;
mod clone_git;
mod clone_pack;
mod clone_stream;
pub mod config;
pub mod download;
pub mod identity;
pub mod image;
mod image_disk;
mod image_lock;
mod image_publish;
pub mod instance;
pub mod linux;
pub mod macos;
pub mod macos_helper;
pub(crate) mod macos_host;
pub(crate) mod macos_locks;
mod macos_runtime;
mod migration;
pub mod mounts;
pub mod path_identity;
pub mod paths;
pub mod protocol;
pub mod provider;
mod reset;
mod reset_fs;
pub mod resources;
mod seed;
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
    ensure_migrated_state, inspect_active_state,
};
pub use macos_host::is_host_supported;
pub use macos_locks::InstanceLock;
pub use protocol::SandboxLivePolicy;
pub use provider::{
    CloneOutcome, CloneRequest, CloneTarget, CloneTransferCheck, HostIdentity, ProgressStage, RecipeKind,
    SandboxEndpoint, SandboxError, SandboxPhase, SandboxProgress, SandboxProvider, SandboxStatus, StartRequest,
};
pub use reset::{
    ExpectedResetWipe, ResetActiveTarget, SweptLegacyTarget, next_generation_floor, stop_extra_generations,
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

    /// Load and validate `gen-<gen_id>/identity.json`, reporting `Corrupt` if
    /// the stored generation number disagrees with `gen_id`.
    pub fn load_generation_identity(&self, gen_id: u64) -> IdentityLoad {
        let id_path = self.paths.generation_dir(gen_id).join("identity.json");
        match load_persisted_identity_at(&id_path) {
            IdentityLoad::Valid(id) if id.generation != gen_id => IdentityLoad::Corrupt(format!(
                "sandbox generation gen-{gen_id} identity declares generation {}",
                id.generation
            )),
            other => other,
        }
    }

    /// Read the persisted public key for one specific generation, if valid and
    /// matching `gen_id`.
    pub fn generation_public_key(&self, gen_id: u64) -> Option<String> {
        match self.load_generation_identity(gen_id) {
            IdentityLoad::Valid(id) => Some(id.public_key),
            IdentityLoad::Missing | IdentityLoad::Corrupt(_) => None,
        }
    }

    /// Read any valid persisted public key from `gen-<gen_id>/identity.json`
    /// even if its generation field is mismatched (used only for defensive host
    /// admission blocking).
    pub fn all_persisted_generation_keys(&self) -> Vec<String> {
        self.scan_persisted_generation_keys().0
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

    /// Read-only inspection of durable instance state (or detected legacy
    /// instance) without writing `active.json` or importing `sandbox.toml`.
    pub fn inspect_active_state(&self) -> Result<ActiveState, SandboxError> {
        inspect_active_state(&self.paths, macos_locks::is_vm_lock_held_in)
    }

    /// Load (or adopt/migrate from legacy v0.2.x) the durable instance state.
    pub fn active_state(&self) -> Result<ActiveState, SandboxError> {
        ensure_migrated_state(&self.paths, macos_locks::is_vm_lock_held_in)
    }

    /// Persist updated durable instance state (`active.json`).
    pub fn save_active_state(&self, state: &ActiveState) -> Result<(), SandboxError> {
        state.save(&self.paths.active_state_file())
    }

    fn has_existing_disk_or_unknown(&self) -> bool {
        self.inspect_active_state().map_or(true, |active| has_existing_disk(&self.paths, Some(&active)))
    }

    /// Read `config.toml` and fail-closed network policy without mutating disk
    /// or canonicalizing configured mounts (never stalls on disconnected NFS).
    pub fn load_config_fast(&self) -> (SandboxConfig, Vec<String>) {
        let cfg_file = self.paths.config_file();
        let loaded = SandboxConfig::load_detailed(&cfg_file);
        let (mut cfg, mut problems) = (loaded.config, loaded.problems);
        if let Some(legacy_err) = instance::pending_legacy_config_problem(&self.paths) {
            problems.push(legacy_err);
        }
        if !loaded.has_network && self.has_existing_disk_or_unknown() {
            cfg.network = NetworkMode::Offline;
            let state = if cfg_file.is_file() { "omits network policy" } else { "is missing" };
            problems.push(format!("sandbox config.toml {state} for an existing disk; failing closed to offline"));
        }
        (cfg, problems)
    }

    /// Validate configured mounts independently of fast config loading,
    /// including pinned canonical-path checks so redirected symlinks surface
    /// before restart.
    pub fn validate_mounts_problems(&self, cfg: &SandboxConfig) -> Vec<String> {
        cfg.mounts
            .iter()
            .filter_map(|m| {
                mounts::validate_pinned_mount(m, &self.paths).err().map(|e| format!("mount '{}': {e}", m.guest_name))
            })
            .collect()
    }

    /// Read `sandbox.toml` with mount validation diagnostics in `problems`.
    pub fn load_config(&self) -> (SandboxConfig, Vec<String>) {
        let (cfg, mut problems) = self.load_config_fast();
        problems.extend(self.validate_mounts_problems(&cfg));
        (cfg, problems)
    }

    /// Complete any pending legacy migration first, then reload `config.toml`
    /// before a partial patch, propagating failed imports when no destination
    /// config exists yet and failing closed to `Offline` if an existing disk
    /// (or unreadable metadata) omits an explicit network policy.
    pub fn load_config_for_mutation(&self) -> Result<SandboxConfig, SandboxError> {
        crate::reset_fs::ensure_unredirected_native_root(&self.paths)?;
        let state = match self.active_state() {
            Ok(s) => Some(s),
            Err(err) if self.should_block_mutation_on_state_error(&err) => return Err(err),
            Err(_) => None,
        };
        let (mut cfg, has_network) = SandboxConfig::load_strict_detailed(&self.paths.config_file())?
            .unwrap_or((SandboxConfig::default(), false));
        if !has_network && (state.is_none() || has_existing_disk(&self.paths, state.as_ref())) {
            cfg.network = NetworkMode::Offline;
        }
        Ok(cfg)
    }

    fn should_block_mutation_on_state_error(&self, err: &SandboxError) -> bool {
        if matches!(err, SandboxError::Io(_)) {
            return true;
        }
        if self.paths.config_file().is_file() {
            return false;
        }
        !matches!(err, SandboxError::RecoveryRequired(_))
            || migration::has_pending_legacy_config(&self.paths).unwrap_or(true)
    }

    /// Validate scalars and pinned mounts, then persist `config.toml` atomically.
    pub fn save_config(&self, config: &SandboxConfig) -> Result<(), SandboxError> {
        crate::reset_fs::ensure_unredirected_native_root(&self.paths)?;
        config.validate_pinned_mounts(&self.paths)?;
        config.save(&self.paths.config_file())
    }
    /// Persist `config.toml` after validating scalar fields only (for mount cleanup).
    pub fn save_config_scalars_only(&self, config: &SandboxConfig) -> Result<(), SandboxError> {
        crate::reset_fs::ensure_unredirected_native_root(&self.paths)?;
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
        config.validate_pinned_mounts(&self.paths)?;
        self.provider.preflight_start(config)
    }
    /// Ensure the signed base image is present and verified locally.
    pub fn ensure_base_image_with_progress(
        &self,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<Option<BaseImageLayout>, SandboxError> {
        self.provider.ensure_base_image_with_progress(on_progress)
    }
    /// Ensure a signed base image compatible with `config` is present and verified locally.
    pub fn ensure_base_image_for_config(
        &self,
        config: &SandboxConfig,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<Option<BaseImageLayout>, SandboxError> {
        self.provider.ensure_base_image_for_config(config, on_progress)
    }
    /// Start (or reconnect to) the sandbox VM while streaming live progress.
    pub fn start_with_progress(
        &self,
        config: &SandboxConfig,
        host: &HostIdentity,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<SandboxStatus, SandboxError> {
        config.validate_pinned_mounts(&self.paths)?;
        self.provider.start_with_progress(config, host, on_progress)
    }

    /// Start (or reconnect to) the sandbox VM reusing a pre-verified base image.
    pub fn start_prepared_with_progress(
        &self,
        req: StartRequest<'_>,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<SandboxStatus, SandboxError> {
        req.config.validate_pinned_mounts(&self.paths)?;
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
