//! macOS sandbox recipe powered by Apple `Virtualization.framework` via the
//! detached `yori-vm` Swift helper binary. Supports monotonic instance
//! generations, durable intents, and backward-compatible v0.2.x adoption.

use crate::clone_pack::{open_verified_source_dir, package_host_project};
use crate::config::{SandboxConfig, SandboxPaths};
use crate::download::download_signed_image_cancellable;
use crate::identity::IdentityLoad;
use crate::image::{ImageStatus, create_private_dir, ensure_instance_disk, stage_seed_dir_in};
use crate::instance::{ActiveState, LifecycleIntent, ensure_migrated_state, find_existing_generations};
use crate::macos_helper::{
    SpawnedHelper, VmLockState, acquire_instance_lock_in, is_vm_lock_held_in, locate_helper_for, spawn_detached_helper,
    vm_lock_state_in,
};
pub use crate::macos_runtime::LaunchSpec;
use crate::macos_runtime::{
    LaunchSpecInput, LaunchTarget, clear_generation_dir, create_config_if_absent, inspect_effective_base_image_quick,
    parse_clone_reply, resolve_base_image, status_for_lock_state, status_from_reply, stop_supervisor_in,
    supervisor_matches_state, verify_running_identity, write_launch_spec,
};
use crate::protocol::{ControlRequest, ControlResponse, send_request};
use crate::provider::{
    CloneOutcome, CloneTarget, HostIdentity, ProgressStage, RecipeKind, SandboxError, SandboxPhase, SandboxProgress,
    SandboxProvider, SandboxStatus,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub use crate::macos_helper::{YORI_VM_BIN_ENV, locate_helper_for as locate_helper};

const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);
const BOOT_TIMEOUT: Duration = Duration::from_secs(60);
const CLONE_TIMEOUT: Duration = Duration::from_secs(120);

/// Apple Silicon `Virtualization.framework` provider.
pub struct MacOsVirtualizationProvider {
    paths: SandboxPaths,
    cancelled: Arc<AtomicBool>,
}

impl MacOsVirtualizationProvider {
    pub fn new(paths: SandboxPaths) -> Self {
        Self::with_cancelled(paths, Arc::new(AtomicBool::new(false)))
    }

    pub fn with_cancelled(paths: SandboxPaths, cancelled: Arc<AtomicBool>) -> Self {
        Self { paths, cancelled }
    }

    fn check_cancelled(&self) -> Result<(), SandboxError> {
        if self.cancelled.load(Ordering::SeqCst) {
            return Err(SandboxError::HelperFailed("sandbox operation cancelled because daemon is stopping".into()));
        }
        Ok(())
    }

    fn load_state(&self) -> Result<ActiveState, SandboxError> {
        ensure_migrated_state(&self.paths, is_vm_lock_held_in)
    }

    fn query_live_in(&self, dir: &Path, state: &ActiveState) -> Option<ControlResponse> {
        let sock = SandboxPaths::control_socket_in(dir);
        if !sock.exists() || !is_vm_lock_held_in(dir) {
            return None;
        }
        let reply = send_request(&sock, &ControlRequest::Status, CONTROL_TIMEOUT).ok()?;
        if !supervisor_matches_state(&reply, state) {
            return None;
        }
        Some(reply)
    }

    fn status_from_reply(&self, state: &ActiveState, reply: &ControlResponse) -> SandboxStatus {
        status_from_reply(&self.paths, state, reply)
    }

    fn prepare_launch(
        &self,
        target: LaunchTarget<'_>,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<(PathBuf, PathBuf), SandboxError> {
        let image = resolve_base_image(&self.paths, &self.cancelled, on_progress)?;
        self.check_cancelled()?;
        let helper = locate_helper_for(self.paths.updater_dir.as_deref(), &self.paths.yori_home)?;
        on_progress(SandboxProgress::with_stage(ProgressStage::PreparingDisk, "Preparing isolated sandbox disk…"));
        create_private_dir(target.dir)?;
        create_config_if_absent(&self.paths.config_file(), target.config)?;
        ensure_instance_disk(&image.rootfs, &SandboxPaths::disk_image_in(target.dir), target.config.disk_gib)?;
        stage_seed_dir_in(&SandboxPaths::seed_dir_in(target.dir), target.config, target.host)?;

        let sock = SandboxPaths::control_socket_in(target.dir);
        if sock.exists() {
            let _ = fs::remove_file(&sock);
        }
        let launch_path = write_launch_spec(LaunchSpecInput {
            paths: &self.paths,
            dir: target.dir,
            generation: target.generation,
            config: target.config,
            image: &image,
            control_socket: sock,
        })?;
        Ok((helper, launch_path))
    }

    fn try_reconnect_live(
        &self,
        state: &ActiveState,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<Option<SandboxStatus>, SandboxError> {
        let Some(dir) = state.active_dir(&self.paths) else { return Ok(None) };
        if let Some(reply) = self.query_live_in(&dir, state)
            && reply.phase == "running"
            && reply.endpoint().is_some()
        {
            return Ok(Some(self.status_from_reply(state, &reply)));
        }
        match vm_lock_state_in(&dir) {
            VmLockState::Held => {
                on_progress(SandboxProgress::with_stage(ProgressStage::Booting, "Waiting for sandbox VM…"));
                self.wait_for_ready(&dir, state, None, Instant::now() + BOOT_TIMEOUT).map(Some)
            }
            VmLockState::Unknown(why) => {
                Err(SandboxError::HelperFailed(format!("cannot verify sandbox supervisor lock: {why}")))
            }
            VmLockState::Unlocked => Ok(None),
        }
    }

    fn stop_in(&self, dir: &Path) -> Result<SandboxStatus, SandboxError> {
        stop_supervisor_in(dir, CONTROL_TIMEOUT)
    }

    fn wait_for_ready(
        &self,
        dir: &Path,
        state: &ActiveState,
        spawned: Option<&SpawnedHelper>,
        deadline: Instant,
    ) -> Result<SandboxStatus, SandboxError> {
        while Instant::now() < deadline {
            self.check_cancelled()?;
            if let Some(reply) = self.query_live_in(dir, state) {
                if reply.phase == "running" && reply.endpoint().is_some() {
                    return Ok(self.status_from_reply(state, &reply));
                }
                if reply.phase == "error" {
                    let msg = reply.error.unwrap_or_else(|| "sandbox failed during boot".into());
                    return Err(SandboxError::HelperFailed(msg));
                }
            }
            if let Some(err) = spawned.and_then(SpawnedHelper::early_exit_error) {
                return Err(SandboxError::HelperFailed(err));
            }
            thread::sleep(Duration::from_millis(200));
        }
        Err(SandboxError::HelperFailed(format!(
            "sandbox VM did not become ready within {} s (see {})",
            BOOT_TIMEOUT.as_secs(),
            SandboxPaths::console_log_in(dir).display()
        )))
    }

    fn active_dir_status(&self, dir: &Path, state: &ActiveState) -> Option<SandboxStatus> {
        let disk_exists = SandboxPaths::disk_image_in(dir).is_file();
        let fresh_boot = state.enrolled_public_key.is_none()
            && matches!(
                state.intent,
                Some(LifecycleIntent::Starting { generation, fresh_generation: true })
                if state.active_generation == Some(generation)
            );
        if disk_exists && !fresh_boot && matches!(state.load_identity(&self.paths), IdentityLoad::Missing) {
            return Some(SandboxStatus {
                phase: SandboxPhase::IdentityMismatch,
                endpoint: None,
                detail: Some(
                    "sandbox disk exists without a verified identity.json; use Reset disk to recreate safely".into(),
                ),
                restart_needed: false,
            });
        }
        if let Some(reply) = self.query_live_in(dir, state) {
            return Some(self.status_from_reply(state, &reply));
        }
        if let Some(unreachable) = status_for_lock_state(vm_lock_state_in(dir)) {
            return Some(unreachable);
        }
        (state.enrolled_public_key.is_some() && !disk_exists).then(|| SandboxStatus {
            phase: SandboxPhase::RecoveryRequired,
            endpoint: None,
            detail: Some("sandbox disk for enrolled generation is missing; run Reset disk to recreate safely".into()),
            restart_needed: false,
        })
    }
}

impl SandboxProvider for MacOsVirtualizationProvider {
    fn recipe(&self) -> RecipeKind {
        RecipeKind::MacOsVirtualization
    }

    fn is_supported(&self) -> bool {
        cfg!(all(target_os = "macos", target_arch = "aarch64"))
    }

    fn status(&self) -> SandboxStatus {
        let state = match self.load_state() {
            Ok(s) => s,
            Err(SandboxError::RecoveryRequired(why)) => {
                return SandboxStatus {
                    phase: SandboxPhase::RecoveryRequired,
                    endpoint: None,
                    detail: Some(why),
                    restart_needed: false,
                };
            }
            Err(e) => return SandboxStatus::error(e.to_string()),
        };
        if let IdentityLoad::Corrupt(why) = state.load_identity(&self.paths) {
            return SandboxStatus {
                phase: SandboxPhase::IdentityMismatch,
                endpoint: None,
                detail: Some(why),
                restart_needed: false,
            };
        }
        if let Some(dir) = state.active_dir(&self.paths)
            && let Some(status) = self.active_dir_status(&dir, &state)
        {
            return status;
        }
        match inspect_effective_base_image_quick(&self.paths) {
            ImageStatus::Ready(_) => SandboxStatus::off(),
            ImageStatus::Missing(why) => SandboxStatus::image_missing(why),
            ImageStatus::Corrupt(why) => SandboxStatus::error(why),
        }
    }

    fn start(&self, config: &SandboxConfig, host: &HostIdentity) -> Result<SandboxStatus, SandboxError> {
        self.start_with_progress(config, host, &mut |_| {})
    }

    fn start_with_progress(
        &self,
        config: &SandboxConfig,
        host: &HostIdentity,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<SandboxStatus, SandboxError> {
        if !self.is_supported() {
            return Err(SandboxError::UnsupportedPlatform(
                "Apple Virtualization.framework requires macOS on Apple Silicon".into(),
            ));
        }
        let _lock = acquire_instance_lock_in(&self.paths.instance_root())?;
        let mut state = self.load_state()?;
        if matches!(state.intent, Some(LifecycleIntent::Resetting { .. })) {
            return Err(SandboxError::RecoveryRequired(
                "previous sandbox disk reset did not finish; run Reset disk to complete recovery".into(),
            ));
        }
        if let IdentityLoad::Corrupt(why) = state.load_identity(&self.paths) {
            return Err(SandboxError::Config(format!("corrupt sandbox identity ({why}); use Reset disk")));
        }

        if let Some(live) = self.try_reconnect_live(&state, on_progress)? {
            return Ok(live);
        }

        let generation = state.active_generation.unwrap_or_else(|| state.allocate_generation());
        let dir = state.active_dir(&self.paths).unwrap_or_else(|| self.paths.generation_dir(generation));
        let disk_exists = SandboxPaths::disk_image_in(&dir).is_file();
        if state.enrolled_public_key.is_some() && !disk_exists {
            return Err(SandboxError::RecoveryRequired(
                "sandbox disk for enrolled generation is missing; run Reset disk to recreate safely".into(),
            ));
        }
        let already_fresh = state.enrolled_public_key.is_none()
            && matches!(
                state.intent,
                Some(LifecycleIntent::Starting { generation: g, fresh_generation: true }) if g == generation
            );
        let fresh_generation = already_fresh || !disk_exists;
        self.check_cancelled()?;
        state.intent = Some(LifecycleIntent::Starting { generation, fresh_generation });
        state.save(&self.paths.active_state_file())?;

        let target = LaunchTarget { dir: &dir, generation, config, host };
        let (helper, launch_path) = self.prepare_launch(target, on_progress)?;
        self.check_cancelled()?;
        on_progress(SandboxProgress::with_stage(ProgressStage::Booting, "Booting Linux sandbox VM…"));
        let spawned = spawn_detached_helper(&helper, &launch_path, &dir.join("startup.err"))?;
        on_progress(SandboxProgress::with_stage(ProgressStage::Authenticating, "Waiting for sandbox daemon…"));
        self.wait_for_ready(&dir, &state, Some(&spawned), Instant::now() + BOOT_TIMEOUT)
    }

    fn stop(&self) -> Result<SandboxStatus, SandboxError> {
        let _lock = acquire_instance_lock_in(&self.paths.instance_root())?;
        match self.load_state() {
            Ok(state) => match state.active_dir(&self.paths) {
                Some(dir) => self.stop_in(&dir),
                None => Ok(SandboxStatus::off()),
            },
            Err(SandboxError::RecoveryRequired(_)) => {
                for gen_id in find_existing_generations(&self.paths.instance_root()) {
                    self.stop_in(&self.paths.generation_dir(gen_id))?;
                }
                Ok(SandboxStatus::off())
            }
            Err(err) => Err(err),
        }
    }

    fn reset(&self) -> Result<SandboxStatus, SandboxError> {
        let _lock = acquire_instance_lock_in(&self.paths.instance_root())?;
        let mut state = self.load_state()?;
        let old_key = match state.load_identity(&self.paths) {
            IdentityLoad::Valid(id) => Some(id.public_key),
            IdentityLoad::Missing | IdentityLoad::Corrupt(_) => None,
        };
        if let Some(generation) = state.active_generation {
            state.intent =
                Some(LifecycleIntent::Resetting { generation, public_key: old_key, extra_public_keys: Vec::new() });
            state.save(&self.paths.active_state_file())?;
        }
        if let Some(dir) = state.active_dir(&self.paths) {
            self.stop_in(&dir)?;
            clear_generation_dir(&dir, state.legacy_dir.is_some())?;
        }
        state.active_generation = None;
        state.legacy_dir = None;
        state.intent = None;
        state.save(&self.paths.active_state_file())?;
        Ok(self.status())
    }

    fn repair_base_image(&self) -> Result<SandboxStatus, SandboxError> {
        self.repair_base_image_with_progress(&mut |_| {})
    }

    fn repair_base_image_with_progress(
        &self,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<SandboxStatus, SandboxError> {
        let _lock = acquire_instance_lock_in(&self.paths.instance_root())?;
        download_signed_image_cancellable(&self.paths.image_dir(), &self.cancelled, on_progress)?;
        Ok(self.status())
    }

    fn clone_project(
        &self,
        host_folder: &Path,
        project_name: &str,
        target: &CloneTarget,
    ) -> Result<CloneOutcome, SandboxError> {
        let source_dir = open_verified_source_dir(host_folder)?;
        let (state, dir, sock) = self.require_running_control_socket()?;
        let persisted = verify_running_identity(&self.paths, &state, &dir, target, CONTROL_TIMEOUT)?;
        let staging = dir.join("staging");
        create_private_dir(&staging)?;

        let (bundle_path, is_git) =
            package_host_project(&source_dir, host_folder, &staging, project_name, CLONE_TIMEOUT, &self.cancelled)?;
        // Re-verify right before transfer so a supervisor swap during packaging cannot receive the archive.
        if let Err(err) = verify_running_identity(&self.paths, &state, &dir, target, CONTROL_TIMEOUT) {
            let _ = fs::remove_file(&bundle_path);
            return Err(err);
        }
        let req = ControlRequest::CloneProject {
            project_name: project_name.to_string(),
            bundle_path: bundle_path.to_string_lossy().into_owned(),
            is_git,
            expected_generation: Some(target.generation),
            expected_pubkey: Some(persisted.public_key),
        };
        let reply = send_request(&sock, &req, CLONE_TIMEOUT);
        let _ = fs::remove_file(&bundle_path);
        parse_clone_reply(reply?)
    }
}

impl MacOsVirtualizationProvider {
    fn require_running_control_socket(&self) -> Result<(ActiveState, PathBuf, PathBuf), SandboxError> {
        let state = self.load_state()?;
        let dir = state
            .active_dir(&self.paths)
            .ok_or_else(|| SandboxError::NotRunning("start sandbox before cloning a project".into()))?;
        let sock = SandboxPaths::control_socket_in(&dir);
        if !sock.exists() {
            return Err(SandboxError::NotRunning("start sandbox before cloning a project".into()));
        }
        Ok((state, dir, sock))
    }
}
