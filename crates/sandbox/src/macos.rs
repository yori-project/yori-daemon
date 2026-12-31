//! macOS sandbox recipe powered by Apple `Virtualization.framework` via the
//! detached `yori-vm` Swift helper binary. Supports monotonic instance
//! generations, durable intents, and backward-compatible v0.2.x adoption.

use crate::clone_pack::{open_verified_source_dir, package_host_project};
use crate::config::{SandboxConfig, SandboxPaths};
use crate::download::download_signed_image_cancellable;
use crate::identity::IdentityLoad;
use crate::image::{ImageStatus, create_private_dir};
use crate::instance::{ActiveState, LifecycleIntent, ensure_migrated_state};
use crate::macos_helper::{
    SpawnedHelper, VmLockState, acquire_instance_lock_in, is_vm_lock_held_in, locate_helper_for, spawn_detached_helper,
    vm_lock_state_in,
};
pub use crate::macos_runtime::LaunchSpec;
use crate::macos_runtime::{
    LaunchSpecInput, LaunchTarget, inspect_effective_base_image_quick, parse_clone_reply, prepare_launch_files,
    reset_state_in, resolve_base_image, status_for_lock_state, status_from_reply, stop_all_generations_in,
    stop_supervisor_in, supervisor_matches_state, verify_running_identity,
};
use crate::protocol::{ControlRequest, ControlResponse, send_request};
use crate::provider::{
    CloneOutcome, CloneRequest, CloneTarget, CloneTransferCheck, HostIdentity, ProgressStage, RecipeKind, SandboxError,
    SandboxPhase, SandboxProgress, SandboxProvider, SandboxStatus,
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
        let launch_path = prepare_launch_files(
            LaunchSpecInput {
                paths: &self.paths,
                dir: target.dir,
                generation: target.generation,
                config: target.config,
                image: &image,
                control_socket: SandboxPaths::control_socket_in(target.dir),
            },
            target.host,
        )?;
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
            return Some(SandboxStatus::with_phase(
                SandboxPhase::IdentityMismatch,
                "sandbox disk exists without a verified identity.json; use Reset disk to recreate safely",
            ));
        }
        if let Some(reply) = self.query_live_in(dir, state) {
            return Some(self.status_from_reply(state, &reply));
        }
        if let Some(unreachable) = status_for_lock_state(vm_lock_state_in(dir)) {
            return Some(unreachable);
        }
        (state.enrolled_public_key.is_some() && !disk_exists).then(|| {
            SandboxStatus::with_phase(
                SandboxPhase::RecoveryRequired,
                "sandbox disk for enrolled generation is missing; run Reset disk to recreate safely",
            )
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
                return SandboxStatus::with_phase(SandboxPhase::RecoveryRequired, why);
            }
            Err(e) => return SandboxStatus::error(e.to_string()),
        };
        if let IdentityLoad::Corrupt(why) = state.load_identity(&self.paths) {
            return SandboxStatus::with_phase(SandboxPhase::IdentityMismatch, why);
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

    fn ensure_base_image_with_progress(
        &self,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<(), SandboxError> {
        if !self.is_supported() {
            return Err(SandboxError::UnsupportedPlatform(
                "Apple Virtualization.framework requires macOS on Apple Silicon".into(),
            ));
        }
        let _lock = acquire_instance_lock_in(&self.paths.instance_root())?;
        resolve_base_image(&self.paths, &self.cancelled, on_progress)?;
        Ok(())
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
        let mut status = self.wait_for_ready(&dir, &state, Some(&spawned), Instant::now() + BOOT_TIMEOUT)?;
        status.spawned_new = true;
        Ok(status)
    }

    fn stop(&self) -> Result<SandboxStatus, SandboxError> {
        let _lock = acquire_instance_lock_in(&self.paths.instance_root())?;
        match self.load_state() {
            Ok(state) => {
                if let Some(dir) = state.active_dir(&self.paths) {
                    self.stop_in(&dir)?;
                }
                if matches!(state.intent, Some(LifecycleIntent::Resetting { .. })) {
                    stop_all_generations_in(&self.paths, CONTROL_TIMEOUT)?;
                }
                Ok(SandboxStatus::off())
            }
            Err(SandboxError::RecoveryRequired(_)) => {
                stop_all_generations_in(&self.paths, CONTROL_TIMEOUT)?;
                Ok(SandboxStatus::off())
            }
            Err(err) => Err(err),
        }
    }

    fn reset(&self) -> Result<SandboxStatus, SandboxError> {
        let _lock = acquire_instance_lock_in(&self.paths.instance_root())?;
        let state = self.load_state()?;
        reset_state_in(&self.paths, state, CONTROL_TIMEOUT)?;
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
        let req = CloneRequest { host_folder, project_name, target };
        self.clone_project_checked(req, &|| Ok(()))
    }

    fn clone_project_checked(
        &self,
        req: CloneRequest<'_>,
        before_transfer: &CloneTransferCheck,
    ) -> Result<CloneOutcome, SandboxError> {
        let source_dir = open_verified_source_dir(req.host_folder)?;
        let (state, dir, sock) = self.require_running_control_socket()?;
        let persisted = verify_running_identity(&self.paths, &state, &dir, req.target, CONTROL_TIMEOUT)?;
        let staging = dir.join("staging");
        create_private_dir(&staging)?;

        let (bundle_path, is_git) = package_host_project(
            &source_dir,
            req.host_folder,
            &staging,
            req.project_name,
            CLONE_TIMEOUT,
            &self.cancelled,
        )?;
        // Re-verify live supervisor identity and host authorization right before
        // transfer so a swap or host key rotation during packaging aborts cleanly.
        if let Err(err) = before_transfer()
            .and_then(|()| verify_running_identity(&self.paths, &state, &dir, req.target, CONTROL_TIMEOUT).map(|_| ()))
        {
            let _ = fs::remove_file(&bundle_path);
            return Err(err);
        }
        let wire_req = ControlRequest::CloneProject {
            project_name: req.project_name.to_string(),
            bundle_path: bundle_path.to_string_lossy().into_owned(),
            is_git,
            expected_generation: Some(req.target.generation),
            expected_pubkey: Some(persisted.public_key),
        };
        let reply = send_request(&sock, &wire_req, CLONE_TIMEOUT);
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
