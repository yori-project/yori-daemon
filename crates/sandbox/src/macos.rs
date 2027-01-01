//! macOS `Virtualization.framework` sandbox provider via `yori-vm`.

use crate::clone_pack::{lock_and_sweep_clone_staging, open_verified_source_dir, package_host_project};
use crate::config::{SandboxConfig, SandboxPaths};
use crate::download::download_signed_image_cancellable;
use crate::identity::IdentityLoad;
use crate::image::{BaseImageLayout, ImageStatus, VerifiedImageSnapshot, create_private_dir};
use crate::image_publish::{ImageResolveCtx, resolve_base_image_cached};
use crate::instance::{ActiveState, ensure_migrated_state, inspect_active_state};
use crate::macos_helper::{SpawnedHelper, locate_verified_helper_for, spawn_detached_helper};
use crate::macos_locks::{
    INSTANCE_LOCK_TIMEOUT, InstanceLock, VmLockState, acquire_instance_lock_cancellable, is_vm_lock_held_in,
    vm_lock_state_in,
};
pub use crate::macos_runtime::LaunchSpec;
use crate::macos_runtime::{
    LaunchSpecInput, LaunchTarget, inspect_effective_base_image_quick, parse_clone_reply, preflight_active_state,
    prepare_launch_files, reset_state_in, status_for_lock_state, status_from_reply, stop_all_generations_in,
    stop_state_supervisors, supervisor_matches_state, validate_prospective_control_socket, verify_running_identity,
};
use crate::protocol::{ControlRequest, ControlResponse, send_request};
use crate::provider::{
    CloneOutcome, CloneRequest, CloneTarget, CloneTransferCheck, HostIdentity, ProgressStage, RecipeKind, SandboxError,
    SandboxPhase, SandboxProgress, SandboxProvider, SandboxStatus, StartRequest,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub use crate::macos_helper::{YORI_VM_BIN_ENV, locate_helper_for as locate_helper};

const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);
const BOOT_TIMEOUT: Duration = Duration::from_secs(60);
const CLONE_TIMEOUT: Duration = Duration::from_secs(130);

/// Apple Silicon `Virtualization.framework` provider.
pub struct MacOsVirtualizationProvider {
    paths: SandboxPaths,
    cancelled: Arc<AtomicBool>,
    last_verified: Mutex<Option<VerifiedImageSnapshot>>,
}

impl MacOsVirtualizationProvider {
    pub fn new(paths: SandboxPaths) -> Self {
        Self::with_cancelled(paths, Arc::new(AtomicBool::new(false)))
    }
    pub fn with_cancelled(paths: SandboxPaths, cancelled: Arc<AtomicBool>) -> Self {
        Self { paths, cancelled, last_verified: Mutex::new(None) }
    }
    fn check_cancelled(&self) -> Result<(), SandboxError> {
        (!self.cancelled.load(Ordering::SeqCst))
            .then_some(())
            .ok_or_else(|| SandboxError::HelperFailed("sandbox operation cancelled because daemon is stopping".into()))
    }
    fn instance_lock(&self) -> Result<InstanceLock, SandboxError> {
        acquire_instance_lock_cancellable(&self.paths.instance_root(), &self.cancelled, INSTANCE_LOCK_TIMEOUT)
    }
    fn inspect_state(&self) -> Result<ActiveState, SandboxError> {
        inspect_active_state(&self.paths, is_vm_lock_held_in)
    }
    fn load_state(&self) -> Result<ActiveState, SandboxError> {
        ensure_migrated_state(&self.paths, is_vm_lock_held_in)
    }
    fn query_raw_live_in(&self, dir: &Path) -> Option<ControlResponse> {
        let sock = SandboxPaths::control_socket_in(dir);
        (crate::macos_runtime::is_non_symlink_socket(&sock) && is_vm_lock_held_in(dir))
            .then(|| send_request(&sock, &ControlRequest::Status, CONTROL_TIMEOUT).ok())
            .flatten()
    }
    fn query_live_in(&self, dir: &Path, state: &ActiveState) -> Option<ControlResponse> {
        self.query_raw_live_in(dir).filter(|reply| supervisor_matches_state(reply, state))
    }
    fn image_ctx(&self, prefer_telemetry: bool) -> ImageResolveCtx<'_> {
        ImageResolveCtx { paths: &self.paths, cache: &self.last_verified, cancelled: &self.cancelled, prefer_telemetry }
    }
    fn acquire_image_lock(&self) -> Result<crate::download::ImageCacheLock, SandboxError> {
        self.paths.ensure_unredirected_image_dir()?;
        crate::download::acquire_image_cache_lock(&self.paths.image_dir(), &self.cancelled)
    }
    fn prepare_launch(
        &self,
        target: LaunchTarget<'_>,
        preverified: Option<&BaseImageLayout>,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<(PathBuf, PathBuf), SandboxError> {
        let img_lock = self.acquire_image_lock()?;
        let auto = target.config.resource_mode == crate::resources::ResourceMode::Auto;
        let locked_image = resolve_base_image_cached(self.image_ctx(auto), preverified, on_progress, &img_lock)?;
        self.check_cancelled()?;
        let helper = locate_verified_helper_for(self.paths.updater_dir.as_deref(), &self.paths.yori_home)?;
        on_progress(SandboxProgress::with_stage(ProgressStage::PreparingDisk, "Preparing isolated sandbox disk…"));
        let control_socket = SandboxPaths::validate_control_socket_path(target.dir)?;
        let LaunchTarget { dir, generation, config, host } = target;
        let spec = LaunchSpecInput {
            paths: &self.paths,
            dir,
            generation,
            config,
            image: &locked_image.snapshot,
            control_socket,
        };
        Ok((helper, prepare_launch_files(spec, host)?))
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
            return Ok(Some(status_from_reply(&self.paths, state, &reply)));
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
    fn wait_for_ready(
        &self,
        dir: &Path,
        state: &ActiveState,
        spawned: Option<&SpawnedHelper>,
        deadline: Instant,
    ) -> Result<SandboxStatus, SandboxError> {
        let spawned_pid = spawned.map(SpawnedHelper::pid);
        while Instant::now() < deadline {
            self.check_cancelled()?;
            let early_exit = spawned.and_then(SpawnedHelper::early_exit_error);
            if let Some(reply) = self.query_raw_live_in(dir)
                && let Some(res) = crate::macos_helper::evaluate_ready_reply(
                    &self.paths,
                    state,
                    &reply,
                    (spawned_pid, early_exit.is_some()),
                )
            {
                return res;
            }
            if let Some(err) = early_exit {
                return Err(SandboxError::HelperFailed(err));
            }
            thread::sleep(Duration::from_millis(200));
        }
        let log = SandboxPaths::console_log_in(dir);
        Err(SandboxError::HelperFailed(format!(
            "sandbox VM did not become ready within {} s (see {})",
            BOOT_TIMEOUT.as_secs(),
            log.display()
        )))
    }
    fn active_dir_status(&self, dir: &Path, state: &ActiveState) -> Option<SandboxStatus> {
        let disk_exists = SandboxPaths::disk_image_in(dir).is_file();
        if let Some(m) = crate::instance::check_disk_identity_status(state, &self.paths, disk_exists) {
            return Some(m);
        }
        if let Some(r) = self.query_live_in(dir, state) {
            return Some(status_from_reply(&self.paths, state, &r));
        }
        if let Some(u) = status_for_lock_state(dir, vm_lock_state_in(dir)) {
            return Some(u);
        }
        ((state.enrolled_public_key.is_some() || state.legacy_dir.is_some()) && !disk_exists).then(|| {
            SandboxStatus::with_phase(
                SandboxPhase::RecoveryRequired,
                "sandbox disk for existing generation is missing; run Reset disk to recreate safely",
            )
        })
    }
    fn stopped_state_status(&self, state: &ActiveState) -> SandboxStatus {
        if let Err(e) = crate::instance::validate_startable_state(state, &self.paths) {
            return match e {
                SandboxError::RecoveryRequired(why) => SandboxStatus::with_phase(SandboxPhase::RecoveryRequired, why),
                other => SandboxStatus::error(other.to_string()),
            };
        }
        match inspect_effective_base_image_quick(&self.paths) {
            ImageStatus::Ready(_) => SandboxStatus::off(),
            ImageStatus::Missing(why) => SandboxStatus::image_missing(why),
            ImageStatus::Corrupt(why) => SandboxStatus::error(why),
        }
    }
    fn require_supported(&self) -> Result<(), SandboxError> {
        crate::macos_host::host_unsupported_reason().map_or(Ok(()), |why| Err(SandboxError::UnsupportedPlatform(why)))
    }
    fn launch_new_supervisor(
        &self,
        state: &mut ActiveState,
        req: StartRequest<'_>,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<SandboxStatus, SandboxError> {
        self.check_cancelled()?;
        validate_prospective_control_socket(&self.paths, state)?;
        let (generation, dir) = state.prepare_starting_generation(&self.paths)?;
        create_private_dir(&dir)?;
        let vm_lock = crate::reset_fs::acquire_idle_vm_lock(&dir)?;
        let target = LaunchTarget { dir: &dir, generation, config: req.config, host: req.host };
        let (helper, launch_path) = self.prepare_launch(target, req.base_image, on_progress)?;
        self.check_cancelled()?;
        on_progress(SandboxProgress::with_stage(ProgressStage::Booting, "Booting Linux sandbox VM…"));
        let spawned = spawn_detached_helper(&helper, &launch_path, &dir.join("startup.err"), vm_lock)?;
        on_progress(SandboxProgress::with_stage(ProgressStage::Authenticating, "Waiting for sandbox daemon…"));
        let res = self.wait_for_ready(&dir, state, Some(&spawned), Instant::now() + BOOT_TIMEOUT);
        if res.is_ok() {
            spawned.detach()
        } else {
            spawned.terminate_if_running()
        }
        res
    }
    fn require_running_control_socket(&self) -> Result<(ActiveState, PathBuf, PathBuf), SandboxError> {
        let not_running = || SandboxError::NotRunning("start sandbox before cloning a project".into());
        let state = self.inspect_state()?;
        let dir = state.active_dir(&self.paths).ok_or_else(not_running)?;
        let sock = SandboxPaths::control_socket_in(&dir);
        sock.exists().then_some((state, dir, sock)).ok_or_else(not_running)
    }
}

impl SandboxProvider for MacOsVirtualizationProvider {
    fn recipe(&self) -> RecipeKind {
        RecipeKind::MacOsVirtualization
    }
    fn is_supported(&self) -> bool {
        crate::macos_host::host_unsupported_reason().is_none()
    }
    fn status(&self) -> SandboxStatus {
        if let Some(reason) = crate::macos_host::host_unsupported_reason() {
            return SandboxStatus::unsupported(reason);
        }
        let state = match self.inspect_state() {
            Ok(s) => s,
            Err(SandboxError::RecoveryRequired(why)) => {
                return SandboxStatus::with_phase(SandboxPhase::RecoveryRequired, why);
            }
            Err(e) => return SandboxStatus::error(e.to_string()),
        };
        if let IdentityLoad::Corrupt(why) = state.load_identity(&self.paths) {
            return SandboxStatus::with_phase(SandboxPhase::IdentityMismatch, why);
        }
        if let Some(status) = state.active_dir(&self.paths).and_then(|d| self.active_dir_status(&d, &state)) {
            return status;
        }
        self.stopped_state_status(&state)
    }

    fn has_live_supervisor(&self) -> bool {
        let Ok(state) = self.inspect_state() else { return false };
        let Some(dir) = state.active_dir(&self.paths) else { return false };
        self.query_live_in(&dir, &state).is_some() || status_for_lock_state(&dir, vm_lock_state_in(&dir)).is_some()
    }
    fn preflight_start(&self, config: &SandboxConfig) -> Result<(), SandboxError> {
        self.require_supported()?;
        config.validate(&self.paths)?;
        crate::macos_runtime::canonicalize_and_validate_mounts(&config.mounts, &self.paths)?;
        locate_verified_helper_for(self.paths.updater_dir.as_deref(), &self.paths.yori_home)?;
        let state = self.inspect_state()?;
        preflight_active_state(&self.paths, &state, config.disk_gib)?;
        match inspect_effective_base_image_quick(&self.paths) {
            ImageStatus::Corrupt(why) => Err(SandboxError::ImageCorrupt(why)),
            ImageStatus::Ready(_) | ImageStatus::Missing(_) => Ok(()),
        }
    }
    fn ensure_base_image_with_progress(
        &self,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<Option<BaseImageLayout>, SandboxError> {
        self.ensure_base_image_for_config(&SandboxConfig::default(), on_progress)
    }
    fn ensure_base_image_for_config(
        &self,
        config: &SandboxConfig,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<Option<BaseImageLayout>, SandboxError> {
        self.require_supported()?;
        let _lock = self.instance_lock()?;
        let img_lock = self.acquire_image_lock()?;
        let auto = config.resource_mode == crate::resources::ResourceMode::Auto;
        resolve_base_image_cached(self.image_ctx(auto), None, on_progress, &img_lock)
            .map(|img| Some(img.snapshot.layout))
    }
    fn start(&self, config: &SandboxConfig, host: &HostIdentity) -> Result<SandboxStatus, SandboxError> {
        self.start_prepared_with_progress(StartRequest { config, host, base_image: None }, &mut |_| {})
    }
    fn start_with_progress(
        &self,
        config: &SandboxConfig,
        host: &HostIdentity,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<SandboxStatus, SandboxError> {
        self.start_prepared_with_progress(StartRequest { config, host, base_image: None }, on_progress)
    }
    fn start_prepared_with_progress(
        &self,
        req: StartRequest<'_>,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<SandboxStatus, SandboxError> {
        self.require_supported()?;
        let _lock = self.instance_lock()?;
        let mut state = self.load_state()?;
        crate::instance::validate_startable_state(&state, &self.paths)?;
        if let Some(live) = self.try_reconnect_live(&state, on_progress)? {
            return Ok(live);
        }
        self.launch_new_supervisor(&mut state, req, on_progress)
    }
    fn stop(&self) -> Result<SandboxStatus, SandboxError> {
        crate::reset_fs::ensure_unredirected_native_root(&self.paths)?;
        let _lock = self.instance_lock()?;
        match self.inspect_state() {
            Ok(state) => stop_state_supervisors(&self.paths, &state, CONTROL_TIMEOUT).map(|()| SandboxStatus::off()),
            Err(SandboxError::RecoveryRequired(_) | SandboxError::Config(_)) => {
                stop_all_generations_in(&self.paths, CONTROL_TIMEOUT).map(|()| SandboxStatus::off())
            }
            Err(err) => Err(err),
        }
    }
    fn stop_state_for_reset(&self, state: &ActiveState) -> Result<SandboxStatus, SandboxError> {
        stop_state_supervisors(&self.paths, state, CONTROL_TIMEOUT).map(|()| SandboxStatus::off())
    }
    fn reset(&self) -> Result<SandboxStatus, SandboxError> {
        let _lock = self.instance_lock()?;
        reset_state_in(&self.paths, self.load_state()?, CONTROL_TIMEOUT)?;
        Ok(self.status())
    }
    fn repair_base_image(&self) -> Result<SandboxStatus, SandboxError> {
        self.repair_base_image_with_progress(&mut |_| {})
    }
    fn repair_base_image_with_progress(
        &self,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<SandboxStatus, SandboxError> {
        self.paths.ensure_unredirected_image_dir()?;
        let _lock = self.instance_lock()?;
        download_signed_image_cancellable(&self.paths.image_dir(), &self.cancelled, on_progress)?;
        Ok(self.status())
    }
    fn clone_project(
        &self,
        host_folder: &Path,
        project_name: &str,
        target: &CloneTarget,
    ) -> Result<CloneOutcome, SandboxError> {
        self.clone_project_checked(CloneRequest { host_folder, project_name, target }, &|handoff| handoff())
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
        let _staging_lock = lock_and_sweep_clone_staging(&staging, &self.cancelled)?;

        let packaged = package_host_project(
            &source_dir,
            req.host_folder,
            &staging,
            req.project_name,
            CLONE_TIMEOUT,
            &self.cancelled,
        )?;
        // Re-verify live supervisor identity, then serialize final host-key check
        // with the control-socket handoff so `yori key --new` cannot race in between.
        if let Err(err) = verify_running_identity(&self.paths, &state, &dir, req.target, CONTROL_TIMEOUT) {
            let _ = fs::remove_file(&packaged.path);
            return Err(err);
        }
        let wire_req = ControlRequest::CloneProject {
            project_name: req.project_name.to_string(),
            bundle_path: packaged.path.to_string_lossy().into_owned(),
            is_git: packaged.is_git,
            expected_generation: Some(req.target.generation),
            expected_pubkey: Some(persisted.public_key),
            git_head_ref: packaged.git_head_ref,
        };
        let reply = crate::protocol::send_request_serialized(
            &sock,
            &wire_req,
            (CONTROL_TIMEOUT, CLONE_TIMEOUT),
            before_transfer,
        );
        let _ = fs::remove_file(&packaged.path);
        parse_clone_reply(reply?)
    }
}
