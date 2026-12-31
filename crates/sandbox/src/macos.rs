//! macOS sandbox recipe powered by Apple `Virtualization.framework` via the
//! detached `yori-vm` Swift helper binary. Supports monotonic instance
//! generations, durable intents, and backward-compatible v0.2.x adoption.

use crate::config::{SandboxConfig, SandboxPaths, atomic_write_private};
use crate::download::download_signed_image_with_progress;
use crate::identity::IdentityLoad;
use crate::image::{
    BaseImageLayout, ImageStatus, boot_config_hash, create_private_dir, ensure_instance_disk, stage_seed_dir_in,
};
use crate::instance::{ActiveState, LifecycleIntent, ensure_migrated_state};
use crate::macos_helper::{
    VmLockState, acquire_instance_lock_in, is_terminated, is_vm_lock_held_in, locate_helper_for, package_host_project,
    spawn_detached_helper, vm_lock_state_in,
};
pub use crate::macos_runtime::LaunchSpec;
use crate::macos_runtime::{
    canonicalize_and_validate_mounts, clear_generation_dir, inspect_effective_base_image_quick, resolve_base_image,
    status_for_lock_state, status_from_reply, supervisor_matches_state, verify_running_identity,
};
use crate::protocol::{ControlRequest, ControlResponse, send_request};
use crate::provider::{
    CloneOutcome, CloneTarget, HostIdentity, ProgressStage, RecipeKind, SandboxError, SandboxPhase, SandboxProgress,
    SandboxProvider, SandboxStatus,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

pub use crate::macos_helper::{YORI_VM_BIN_ENV, locate_helper_for as locate_helper};

const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);
const BOOT_TIMEOUT: Duration = Duration::from_secs(60);
const CLONE_TIMEOUT: Duration = Duration::from_secs(120);

/// Apple Silicon `Virtualization.framework` provider.
pub struct MacOsVirtualizationProvider {
    paths: SandboxPaths,
}

impl MacOsVirtualizationProvider {
    pub fn new(paths: SandboxPaths) -> Self {
        Self { paths }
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

    fn status_from_reply(&self, reply: &ControlResponse) -> SandboxStatus {
        status_from_reply(&self.paths, reply)
    }

    fn prepare_launch(
        &self,
        target: LaunchTarget<'_>,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<(PathBuf, PathBuf), SandboxError> {
        let image = resolve_base_image(&self.paths, on_progress)?;
        let helper = locate_helper_for(self.paths.updater_dir.as_deref(), &self.paths.yori_home)?;
        on_progress(SandboxProgress::with_stage(ProgressStage::PreparingDisk, "Preparing isolated sandbox disk…"));
        create_private_dir(target.dir)?;
        ensure_instance_disk(&image.rootfs, &SandboxPaths::disk_image_in(target.dir), target.config.disk_gib)?;
        stage_seed_dir_in(&SandboxPaths::seed_dir_in(target.dir), target.config, target.host)?;

        let sock = SandboxPaths::control_socket_in(target.dir);
        if sock.exists() {
            let _ = fs::remove_file(&sock);
        }
        let launch_path = self.write_launch_spec(target, &image, sock)?;
        Ok((helper, launch_path))
    }

    fn write_launch_spec(
        &self,
        target: LaunchTarget<'_>,
        image: &BaseImageLayout,
        control_socket: PathBuf,
    ) -> Result<PathBuf, SandboxError> {
        let canonical_mounts = canonicalize_and_validate_mounts(&target.config.mounts, &self.paths)?;
        let eff = crate::resources::resolve_resources(target.config, crate::resources::detect_host_resources());
        let spec = LaunchSpec {
            state_dir: target.dir.to_path_buf(),
            control_socket,
            console_log: SandboxPaths::console_log_in(target.dir),
            kernel: image.kernel.clone(),
            initrd: image.initrd.clone(),
            disk: SandboxPaths::disk_image_in(target.dir),
            seed_dir: SandboxPaths::seed_dir_in(target.dir),
            cpus: eff.cpus,
            memory_mib: eff.memory_mib,
            min_memory_mib: Some(eff.min_memory_mib),
            dynamic_memory: eff.dynamic_memory,
            network: target.config.network,
            rosetta: target.config.rosetta,
            config_hash: boot_config_hash(target.config),
            mounts: canonical_mounts,
            generation: Some(target.generation),
        };
        let launch_path = target.dir.join("launch.json");
        let encoded =
            serde_json::to_vec_pretty(&spec).map_err(|e| SandboxError::Io(format!("encode launch.json: {e}")))?;
        atomic_write_private(&launch_path, &encoded)?;
        Ok(launch_path)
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
            return Ok(Some(self.status_from_reply(&reply)));
        }
        match vm_lock_state_in(&dir) {
            VmLockState::Held => {
                on_progress(SandboxProgress::with_stage(ProgressStage::Booting, "Waiting for sandbox VM…"));
                self.wait_for_ready(&dir, state, Instant::now() + BOOT_TIMEOUT).map(Some)
            }
            VmLockState::Unknown(why) => {
                Err(SandboxError::HelperFailed(format!("cannot verify sandbox supervisor lock: {why}")))
            }
            VmLockState::Unlocked => Ok(None),
        }
    }

    fn stop_in(&self, dir: &Path) -> Result<SandboxStatus, SandboxError> {
        let sock = SandboxPaths::control_socket_in(dir);
        if !sock.exists() {
            return match vm_lock_state_in(dir) {
                VmLockState::Unlocked => Ok(SandboxStatus::off()),
                VmLockState::Held => {
                    Err(SandboxError::HelperFailed("sandbox supervisor holds vm.lock without a control socket".into()))
                }
                VmLockState::Unknown(why) => {
                    Err(SandboxError::HelperFailed(format!("cannot verify sandbox supervisor lock: {why}")))
                }
            };
        }
        let reply = match send_request(&sock, &ControlRequest::Stop, CONTROL_TIMEOUT) {
            Ok(r) => r,
            Err(SandboxError::NotRunning(_)) if vm_lock_state_in(dir) == VmLockState::Unlocked => {
                let _ = fs::remove_file(&sock);
                return Ok(SandboxStatus::off());
            }
            Err(err) => return Err(err),
        };
        let pid = reply.pid.filter(|&p| p > 0);
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if is_terminated(pid, &sock, dir) {
                let _ = fs::remove_file(&sock);
                return Ok(SandboxStatus::off());
            }
            thread::sleep(Duration::from_millis(150));
        }
        Err(SandboxError::HelperFailed(
            "sandbox VM did not terminate within 15 s; keeping control socket intact".into(),
        ))
    }

    fn wait_for_ready(
        &self,
        dir: &Path,
        state: &ActiveState,
        deadline: Instant,
    ) -> Result<SandboxStatus, SandboxError> {
        while Instant::now() < deadline {
            if let Some(reply) = self.query_live_in(dir, state) {
                if reply.phase == "running" && reply.endpoint().is_some() {
                    return Ok(self.status_from_reply(&reply));
                }
                if reply.phase == "error" {
                    let msg = reply.error.unwrap_or_else(|| "sandbox failed during boot".into());
                    return Err(SandboxError::HelperFailed(msg));
                }
            }
            thread::sleep(Duration::from_millis(200));
        }
        Err(SandboxError::HelperFailed(format!(
            "sandbox VM did not become ready within {} s (see {})",
            BOOT_TIMEOUT.as_secs(),
            SandboxPaths::console_log_in(dir).display()
        )))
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
        if let Some(dir) = state.active_dir(&self.paths) {
            if let Some(reply) = self.query_live_in(&dir, &state) {
                return self.status_from_reply(&reply);
            }
            if let Some(unreachable) = status_for_lock_state(vm_lock_state_in(&dir)) {
                return unreachable;
            }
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
        state.intent = Some(LifecycleIntent::Starting { generation });
        state.save(&self.paths.active_state_file())?;

        let target = LaunchTarget { dir: &dir, generation, config, host };
        let (helper, launch_path) = self.prepare_launch(target, on_progress)?;
        on_progress(SandboxProgress::with_stage(ProgressStage::Booting, "Booting Linux sandbox VM…"));
        spawn_detached_helper(&helper, &launch_path)?;
        on_progress(SandboxProgress::with_stage(ProgressStage::Authenticating, "Waiting for sandbox daemon…"));
        self.wait_for_ready(&dir, &state, Instant::now() + BOOT_TIMEOUT)
    }

    fn stop(&self) -> Result<SandboxStatus, SandboxError> {
        let _lock = acquire_instance_lock_in(&self.paths.instance_root())?;
        let state = self.load_state()?;
        match state.active_dir(&self.paths) {
            Some(dir) => self.stop_in(&dir),
            None => Ok(SandboxStatus::off()),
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
            state.intent = Some(LifecycleIntent::Resetting { generation, public_key: old_key });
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
        download_signed_image_with_progress(&self.paths.image_dir(), on_progress)?;
        Ok(self.status())
    }

    fn clone_project(
        &self,
        host_folder: &Path,
        project_name: &str,
        target: &CloneTarget,
    ) -> Result<CloneOutcome, SandboxError> {
        let state = self.load_state()?;
        let dir = state
            .active_dir(&self.paths)
            .ok_or_else(|| SandboxError::NotRunning("start sandbox before cloning a project".into()))?;
        let sock = SandboxPaths::control_socket_in(&dir);
        if !sock.exists() {
            return Err(SandboxError::NotRunning("start sandbox before cloning a project".into()));
        }
        let persisted = verify_running_identity(&self.paths, &state, &dir, target, CONTROL_TIMEOUT)?;
        let staging = dir.join("staging");
        create_private_dir(&staging)?;

        let (bundle_path, is_git) = package_host_project(host_folder, &staging, project_name)?;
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

        let reply = reply?;
        if !reply.ok {
            return Err(SandboxError::HelperFailed(reply.error.unwrap_or_else(|| "clone into sandbox failed".into())));
        }
        reply
            .clone_outcome()
            .ok_or_else(|| SandboxError::HelperFailed("sandbox clone succeeded without guest path".into()))
    }
}

struct LaunchTarget<'a> {
    dir: &'a Path,
    generation: u64,
    config: &'a SandboxConfig,
    host: &'a HostIdentity,
}
