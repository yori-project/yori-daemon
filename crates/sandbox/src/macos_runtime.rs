//! Runtime validation, base-image resolution, and live identity verification
//! helpers shared by the macOS virtualization provider.

use crate::config::{MountSpec, NetworkMode, SandboxConfig, SandboxPaths, atomic_write_private};
use crate::download::{download_signed_image_cancellable, recover_interrupted_image_publish};
use crate::identity::{IdentityLoad, derive_key_fingerprint};
use crate::image::{
    BaseImageLayout, ImageStatus, allow_unsigned_dev_images, base_image_is_current, boot_config_hash,
    inspect_base_image, inspect_base_image_quick,
};
use crate::instance::ActiveState;
use crate::protocol::{ControlRequest, ControlResponse, send_request};
use crate::provider::{
    CloneOutcome, CloneTarget, HostIdentity, SandboxError, SandboxPhase, SandboxProgress, SandboxStatus,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Map a non-unlocked `vm.lock` inspection state to `SupervisorUnreachable`.
pub(crate) fn status_for_lock_state(lock: crate::macos_helper::VmLockState) -> Option<SandboxStatus> {
    let detail = match lock {
        crate::macos_helper::VmLockState::Held => {
            "sandbox supervisor holds vm.lock without an answering control socket".into()
        }
        crate::macos_helper::VmLockState::Unknown(why) => format!("cannot inspect sandbox supervisor lock: {why}"),
        crate::macos_helper::VmLockState::Unlocked => return None,
    };
    Some(SandboxStatus::with_phase(SandboxPhase::SupervisorUnreachable, detail))
}

/// Convert a `yori-vm` control `Status` reply into a structured [`SandboxStatus`],
/// using the exact same fail-closed effective policy as `SandboxManager::load_config`.
pub(crate) fn status_from_reply(paths: &SandboxPaths, state: &ActiveState, reply: &ControlResponse) -> SandboxStatus {
    let loaded = SandboxConfig::load_detailed(&paths.config_file());
    let mut cfg = loaded.config;
    if !loaded.has_network && crate::has_existing_disk(paths, Some(state)) {
        cfg.network = NetworkMode::Offline;
    }
    let wanted_hash = boot_config_hash(&cfg);
    let restart_needed = reply.config_hash.as_deref().is_some_and(|running| running != wanted_hash);
    match reply.phase.as_str() {
        "running" => match reply.endpoint() {
            Some(ep) => SandboxStatus::running(ep, restart_needed),
            None => SandboxStatus::starting("waiting for sandbox daemon key"),
        },
        "starting" => SandboxStatus::starting("booting Linux sandbox VM"),
        "stopping" => SandboxStatus::with_phase(SandboxPhase::Stopping, "stopping sandbox VM"),
        _ => SandboxStatus::error(reply.error.clone().unwrap_or_else(|| "sandbox helper reported an error".into())),
    }
}

pub(crate) struct LaunchSpecInput<'a> {
    pub paths: &'a SandboxPaths,
    pub dir: &'a Path,
    pub generation: u64,
    pub config: &'a SandboxConfig,
    pub image: &'a BaseImageLayout,
    pub control_socket: PathBuf,
}

/// Stage disk, seed directory, and `launch.json` for a new `yori-vm` spawn.
pub(crate) fn prepare_launch_files(input: LaunchSpecInput<'_>, host: &HostIdentity) -> Result<PathBuf, SandboxError> {
    crate::image::create_private_dir(input.dir)?;
    create_config_if_absent(&input.paths.config_file(), input.config)?;
    crate::image::ensure_instance_disk(
        &input.image.rootfs,
        &SandboxPaths::disk_image_in(input.dir),
        input.config.disk_gib,
    )?;
    let seed_dir = SandboxPaths::seed_dir_in(input.dir);
    crate::image::stage_seed_dir_in(&seed_dir, input.config, host)?;
    crate::image::verify_image_supports_seed_keys(&seed_dir, &input.image.version)?;
    write_launch_spec(input)
}

/// Write `launch.json` atomically for `yori-vm run --launch`.
pub(crate) fn write_launch_spec(input: LaunchSpecInput<'_>) -> Result<PathBuf, SandboxError> {
    let canonical_mounts = canonicalize_and_validate_mounts(&input.config.mounts, input.paths)?;
    let eff = crate::resources::resolve_resources(input.config, crate::resources::detect_host_resources());
    let spec = LaunchSpec {
        state_dir: input.dir.to_path_buf(),
        control_socket: input.control_socket,
        console_log: SandboxPaths::console_log_in(input.dir),
        kernel: input.image.kernel.clone(),
        initrd: input.image.initrd.clone(),
        disk: SandboxPaths::disk_image_in(input.dir),
        seed_dir: SandboxPaths::seed_dir_in(input.dir),
        cpus: eff.cpus,
        memory_mib: eff.memory_mib,
        min_memory_mib: Some(eff.min_memory_mib),
        dynamic_memory: eff.dynamic_memory,
        network: input.config.network,
        rosetta: input.config.rosetta,
        config_hash: boot_config_hash(input.config),
        mounts: canonical_mounts,
        generation: Some(input.generation),
    };
    let launch_path = input.dir.join("launch.json");
    let encoded = serde_json::to_vec_pretty(&spec).map_err(|e| SandboxError::Io(format!("encode launch.json: {e}")))?;
    atomic_write_private(&launch_path, &encoded)?;
    Ok(launch_path)
}

/// JSON payload passed to `yori-vm run --launch <path>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchSpec {
    pub state_dir: PathBuf,
    pub control_socket: PathBuf,
    pub console_log: PathBuf,
    pub kernel: PathBuf,
    pub initrd: PathBuf,
    pub disk: PathBuf,
    pub seed_dir: PathBuf,
    pub cpus: u32,
    pub memory_mib: u64,
    #[serde(default)]
    pub min_memory_mib: Option<u64>,
    #[serde(default)]
    pub dynamic_memory: bool,
    pub network: NetworkMode,
    pub rosetta: bool,
    pub config_hash: String,
    pub mounts: Vec<MountSpec>,
    #[serde(default)]
    pub generation: Option<u64>,
}

pub(crate) fn inspect_effective_base_image_quick(paths: &SandboxPaths) -> ImageStatus {
    match inspect_base_image_quick(&paths.image_dir()) {
        ImageStatus::Missing(why) => {
            paths.legacy_image_dir().map_or(ImageStatus::Missing(why), |l| inspect_base_image_quick(&l))
        }
        other => other,
    }
}

pub(crate) fn resolve_base_image(
    paths: &SandboxPaths,
    cancelled: &std::sync::atomic::AtomicBool,
    on_progress: &mut dyn FnMut(SandboxProgress),
) -> Result<BaseImageLayout, SandboxError> {
    let image_dir = paths.image_dir();
    recover_interrupted_image_publish(&image_dir);
    match inspect_base_image(&image_dir) {
        ImageStatus::Ready(layout) if base_image_is_current(&layout.version) || allow_unsigned_dev_images() => {
            return Ok(layout);
        }
        ImageStatus::Corrupt(why) => return Err(SandboxError::ImageCorrupt(why)),
        ImageStatus::Ready(_) | ImageStatus::Missing(_) => {}
    }
    if let Some(legacy) = paths.legacy_image_dir()
        && let ImageStatus::Ready(layout) = inspect_base_image(&legacy)
        && (base_image_is_current(&layout.version) || allow_unsigned_dev_images())
    {
        return Ok(layout);
    }
    download_signed_image_cancellable(&image_dir, cancelled, on_progress)
}

pub(crate) fn canonicalize_and_validate_mounts(
    mounts: &[MountSpec],
    paths: &SandboxPaths,
) -> Result<Vec<MountSpec>, SandboxError> {
    mounts
        .iter()
        .map(|m| {
            let canon = fs::canonicalize(&m.host_path)
                .map_err(|e| SandboxError::Config(format!("mount '{}' is inaccessible: {e}", m.host_path.display())))?;
            let spec = MountSpec { host_path: canon, guest_name: m.guest_name.clone() };
            crate::mounts::validate_mount(&spec, paths)?;
            Ok(spec)
        })
        .collect()
}

pub(crate) fn verify_running_identity(
    paths: &SandboxPaths,
    state: &ActiveState,
    dir: &Path,
    target: &CloneTarget,
    timeout: Duration,
) -> Result<crate::identity::PersistedSandboxIdentity, SandboxError> {
    let persisted = load_verified_clone_identity(paths, state, target)?;
    let sock = SandboxPaths::control_socket_in(dir);
    let reply = send_request(&sock, &ControlRequest::Status, timeout)
        .map_err(|_| SandboxError::NotRunning("start sandbox before cloning a project".into()))?;
    if !crate::macos_helper::is_vm_lock_held_in(dir) {
        return Err(SandboxError::NotRunning("sandbox supervisor does not hold vm.lock; refusing clone".into()));
    }
    verify_live_clone_reply(&reply, state, target, &persisted)?;
    Ok(persisted)
}

fn load_verified_clone_identity(
    paths: &SandboxPaths,
    state: &ActiveState,
    target: &CloneTarget,
) -> Result<crate::identity::PersistedSandboxIdentity, SandboxError> {
    let persisted = match state.load_identity(paths) {
        IdentityLoad::Valid(id) => id,
        IdentityLoad::Missing => {
            return Err(SandboxError::Config(
                "sandbox identity is not verified yet; wait for pairing before cloning".into(),
            ));
        }
        IdentityLoad::Corrupt(why) => {
            return Err(SandboxError::Config(format!("corrupt sandbox identity ({why}); use Reset disk")));
        }
    };
    if persisted.public_key != target.public_key || state.active_generation != Some(target.generation) {
        return Err(SandboxError::Config("sandbox identity changed since authentication; refusing clone".into()));
    }
    Ok(persisted)
}

fn verify_live_clone_reply(
    reply: &ControlResponse,
    state: &ActiveState,
    target: &CloneTarget,
    persisted: &crate::identity::PersistedSandboxIdentity,
) -> Result<(), SandboxError> {
    if reply.protocol_version.unwrap_or(1) < 2 || reply.generation.is_none() {
        return Err(SandboxError::Config(
            "running sandbox supervisor does not enforce clone identity binding; restart sandbox before cloning".into(),
        ));
    }
    if reply.generation != Some(target.generation) || state.active_generation != Some(target.generation) {
        return Err(SandboxError::Config("sandbox generation changed; refusing clone".into()));
    }
    let ep = reply
        .endpoint()
        .ok_or_else(|| SandboxError::NotRunning("sandbox VM is not ready for project cloning".into()))?;
    let live_fp = derive_key_fingerprint(&ep.public_key)?;
    if ep.public_key != target.public_key || ep.udp_addr != target.udp_addr || live_fp != persisted.fingerprint {
        return Err(SandboxError::Config(
            "refusing to clone into sandbox whose live endpoint changed; re-authenticate or reset".into(),
        ));
    }
    Ok(())
}

pub(crate) fn supervisor_matches_state(reply: &ControlResponse, state: &ActiveState) -> bool {
    if let Some(live_gen) = reply.generation {
        return state.active_generation == Some(live_gen);
    }
    state.legacy_dir.is_some() && reply.protocol_version.unwrap_or(1) < 2
}

pub(crate) fn clear_generation_dir(dir: &Path, is_legacy: bool) -> Result<(), SandboxError> {
    if !is_legacy {
        return dir
            .exists()
            .then(|| fs::remove_dir_all(dir))
            .transpose()
            .map(|_| ())
            .map_err(|e| SandboxError::Io(format!("remove sandbox generation {}: {e}", dir.display())));
    }
    for rel in ["disk.img", "state.json", "identity.json", "vm.sock", "seed/yori-linux-aarch64"] {
        let p = dir.join(rel);
        match fs::remove_file(&p) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(SandboxError::Io(format!("remove legacy sandbox file {}: {e}", p.display()))),
        }
    }
    remove_path_if_present(&dir.join("staging"))
}

fn remove_path_if_present(path: &Path) -> Result<(), SandboxError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(SandboxError::Io(format!("inspect legacy sandbox path {}: {e}", path.display()))),
    };
    let res = if meta.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
    res.map_err(|e| SandboxError::Io(format!("remove legacy sandbox path {}: {e}", path.display())))
}

pub(crate) fn parse_clone_reply(reply: ControlResponse) -> Result<CloneOutcome, SandboxError> {
    if !reply.ok {
        let raw = reply.error.unwrap_or_else(|| "clone into sandbox failed".into());
        let safe = yori_net::name::shown_lines(&raw).replace('\n', " ");
        let msg = if safe.trim().is_empty() { "clone into sandbox failed".into() } else { safe };
        return Err(SandboxError::HelperFailed(msg));
    }
    reply.clone_outcome().ok_or_else(|| SandboxError::HelperFailed("sandbox clone succeeded without guest path".into()))
}

pub(crate) struct LaunchTarget<'a> {
    pub dir: &'a Path,
    pub generation: u64,
    pub config: &'a SandboxConfig,
    pub host: &'a HostIdentity,
}

pub(crate) fn create_config_if_absent(path: &Path, config: &SandboxConfig) -> Result<(), SandboxError> {
    if let Some(parent) = path.parent() {
        crate::image::create_private_dir(parent)?;
    }
    let encoded = toml::to_string_pretty(config)
        .map_err(|e| SandboxError::Config(format!("failed to encode sandbox.toml: {e}")))?;
    match open_new_private_file(path) {
        Ok(file) => write_and_sync_file(file, path, encoded.as_bytes()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(SandboxError::Io(format!("create {}: {e}", path.display()))),
    }
}

fn open_new_private_file(path: &Path) -> std::io::Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(path)
}

fn write_and_sync_file(mut file: fs::File, path: &Path, bytes: &[u8]) -> Result<(), SandboxError> {
    use std::io::Write;
    file.write_all(bytes).map_err(|e| SandboxError::Io(format!("write {}: {e}", path.display())))?;
    file.sync_all().map_err(|e| SandboxError::Io(format!("sync {}: {e}", path.display())))?;
    path.parent().map_or(Ok(()), crate::config::sync_dir)
}

pub(crate) fn stop_supervisor_in(dir: &Path, control_timeout: Duration) -> Result<SandboxStatus, SandboxError> {
    use crate::macos_helper::{VmLockState, is_terminated, vm_lock_state_in};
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
    let reply = match send_request(&sock, &ControlRequest::Stop, control_timeout) {
        Ok(r) => r,
        Err(SandboxError::NotRunning(_)) if vm_lock_state_in(dir) == VmLockState::Unlocked => {
            let _ = fs::remove_file(&sock);
            return Ok(SandboxStatus::off());
        }
        Err(err) => return Err(err),
    };
    let pid = reply.pid.filter(|&p| p > 0);
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < deadline {
        if is_terminated(pid, &sock, dir) {
            let _ = fs::remove_file(&sock);
            return Ok(SandboxStatus::off());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Err(SandboxError::HelperFailed("sandbox VM did not terminate within 15 s; keeping control socket intact".into()))
}

pub(crate) fn stop_all_generations_in(paths: &SandboxPaths, control_timeout: Duration) -> Result<(), SandboxError> {
    for gen_id in crate::instance::find_existing_generations(&paths.instance_root()) {
        stop_supervisor_in(&paths.generation_dir(gen_id), control_timeout)?;
    }
    Ok(())
}

pub(crate) fn reset_state_in(
    paths: &SandboxPaths,
    mut state: ActiveState,
    control_timeout: Duration,
) -> Result<(), SandboxError> {
    let old_key = match state.load_identity(paths) {
        IdentityLoad::Valid(id) => Some(id.public_key),
        IdentityLoad::Missing | IdentityLoad::Corrupt(_) => None,
    };
    if let Some(generation) = state.active_generation {
        state.intent = Some(crate::instance::LifecycleIntent::Resetting {
            generation,
            public_key: old_key,
            extra_public_keys: Vec::new(),
            sweep_generations: Vec::new(),
            orphan_only: false,
        });
        state.save(&paths.active_state_file())?;
    }
    if let Some(dir) = state.active_dir(paths) {
        stop_supervisor_in(&dir, control_timeout)?;
        remove_generation_files(&dir, state.legacy_dir.is_some())?;
    }
    clear_reset_state(&mut state);
    state.save(&paths.active_state_file())
}

pub(crate) fn clear_reset_state(state: &mut ActiveState) {
    (state.active_generation, state.legacy_dir, state.intent, state.enrolled_public_key) = (None, None, None, None);
}
pub(crate) fn remove_generation_files(dir: &Path, is_legacy: bool) -> Result<(), SandboxError> {
    let _vm_lock = crate::macos_helper::acquire_vm_lock_nonblocking_in(dir)?;
    clear_generation_dir(dir, is_legacy)
}
