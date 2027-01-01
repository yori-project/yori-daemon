//! Runtime validation, base-image resolution, and live identity helpers for macOS.

use crate::config::{MountSpec, NetworkMode, SandboxConfig, SandboxPaths, atomic_write_private};
use crate::identity::{IdentityLoad, derive_key_fingerprint};
use crate::image::{ImageStatus, VerifiedImageSnapshot, boot_config_hash, inspect_base_image_quick};
use crate::instance::ActiveState;
use crate::protocol::{ControlRequest, ControlResponse, send_request};
use crate::provider::{CloneOutcome, CloneTarget, HostIdentity, SandboxError, SandboxPhase, SandboxStatus};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) fn is_non_symlink_socket(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else { return false };
    #[cfg(unix)]
    {
        std::os::unix::fs::FileTypeExt::is_socket(&meta.file_type())
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        false
    }
}

pub(crate) fn status_for_lock_state(dir: &Path, lock: crate::macos_locks::VmLockState) -> Option<SandboxStatus> {
    let detail = match lock {
        crate::macos_locks::VmLockState::Held => "supervisor holds vm.lock without an answering control socket".into(),
        crate::macos_locks::VmLockState::Unknown(why) => format!("cannot inspect vm.lock: {why}"),
        crate::macos_locks::VmLockState::Unlocked => match crate::reset_fs::ensure_no_live_control_socket(dir) {
            Ok(()) => return None,
            Err(why) => why.to_string(),
        },
    };
    Some(SandboxStatus::with_phase(SandboxPhase::SupervisorUnreachable, detail))
}

pub(crate) fn status_from_reply(paths: &SandboxPaths, state: &ActiveState, reply: &ControlResponse) -> SandboxStatus {
    let loaded = SandboxConfig::load_detailed(&paths.config_file());
    let mut cfg = loaded.config;
    if !loaded.has_network && crate::has_existing_disk(paths, Some(state)) {
        cfg.network = NetworkMode::Offline;
    }
    let wanted_hash = boot_config_hash(&cfg);
    // Legacy supervisors omitting `config_hash` cannot prove live mounts/network/resources match.
    let restart_needed = reply.config_hash.as_deref().is_none_or(|running| running != wanted_hash);
    let mut status = match reply.phase.as_str() {
        "running" => match reply.endpoint() {
            Some(ep) => SandboxStatus::running(ep, restart_needed),
            None => SandboxStatus::starting("waiting for sandbox daemon key"),
        },
        "starting" => SandboxStatus::starting("booting Linux sandbox VM"),
        "stopping" => SandboxStatus::with_phase(SandboxPhase::Stopping, "stopping sandbox VM"),
        _ => SandboxStatus::error(reply.error.clone().unwrap_or_else(|| "sandbox helper reported an error".into())),
    };
    status.restart_needed = restart_needed;
    status.live_policy = reply.live_policy();
    status
}

pub(crate) fn query_raw_live_in(dir: &Path, timeout: Duration) -> Option<ControlResponse> {
    let sock = SandboxPaths::control_socket_in(dir);
    (is_non_symlink_socket(&sock) && crate::macos_locks::is_vm_lock_held_in(dir))
        .then(|| send_request(&sock, &ControlRequest::Status, timeout).ok())
        .flatten()
}

pub(crate) fn query_live_in(dir: &Path, state: &ActiveState, timeout: Duration) -> Option<ControlResponse> {
    query_raw_live_in(dir, timeout).filter(|reply| supervisor_matches_state(reply, state))
}

pub(crate) fn attach_live_policy(
    paths: &SandboxPaths,
    dir: &Path,
    state: &ActiveState,
    timeout: Duration,
    target: &mut SandboxStatus,
) {
    if let Some(reply) = query_live_in(dir, state, timeout) {
        apply_live_policy_from_reply(paths, state, &reply, target);
    }
}

pub(crate) fn apply_live_policy_from_reply(
    paths: &SandboxPaths,
    state: &ActiveState,
    reply: &ControlResponse,
    target: &mut SandboxStatus,
) {
    let live = status_from_reply(paths, state, reply);
    (target.live_policy, target.restart_needed) = (live.live_policy, live.restart_needed);
}

pub(crate) struct LaunchSpecInput<'a> {
    pub paths: &'a SandboxPaths,
    pub dir: &'a Path,
    pub generation: u64,
    pub config: &'a SandboxConfig,
    pub image: &'a VerifiedImageSnapshot,
    pub control_socket: PathBuf,
}

pub(crate) fn prepare_launch_files(input: LaunchSpecInput<'_>, host: &HostIdentity) -> Result<PathBuf, SandboxError> {
    SandboxPaths::validate_control_socket_path(input.dir)?;
    input.config.validate_pinned_mounts(input.paths)?;
    crate::image::create_private_dir(input.dir)?;
    crate::clone_pack::try_sweep_abandoned_clone_staging(&input.dir.join("staging"));
    create_config_if_absent(&input.paths.config_file(), input.config)?;
    let seed_dir = SandboxPaths::seed_dir_in(input.dir);
    crate::image::check_image_supports_host_key(input.dir, &host.public_key, &input.image.layout.version)?;
    let disk = SandboxPaths::disk_image_in(input.dir);
    crate::image_disk::ensure_instance_disk_verified(
        &input.image.layout.rootfs,
        &disk,
        input.config.disk_gib,
        Some((input.image.rootfs_stamp(), &input.image.digests.rootfs_sha256)),
    )?;
    let (pinned_kernel, pinned_initrd) =
        crate::image::pin_boot_image_files(input.dir, &input.image.layout, Some(&input.image.digests))?;
    crate::image::stage_seed_dir_in(&seed_dir, input.config, host)?;
    crate::image::verify_image_supports_seed_keys(&seed_dir, &input.image.layout.version)?;
    write_launch_spec(input, pinned_kernel, pinned_initrd)
}

pub(crate) fn write_launch_spec(
    input: LaunchSpecInput<'_>,
    kernel: PathBuf,
    initrd: PathBuf,
) -> Result<PathBuf, SandboxError> {
    let mounts = canonicalize_and_validate_mounts(&input.config.mounts, input.paths)?;
    let eff = crate::resources::resolve_resources(input.config, crate::resources::detect_host_resources());
    let dynamic_memory =
        eff.dynamic_memory && crate::image::base_image_supports_balloon_telemetry(&input.image.layout.version);
    let spec = LaunchSpec {
        state_dir: input.dir.to_path_buf(),
        control_socket: input.control_socket,
        console_log: SandboxPaths::console_log_in(input.dir),
        kernel,
        initrd,
        disk: SandboxPaths::disk_image_in(input.dir),
        seed_dir: SandboxPaths::seed_dir_in(input.dir),
        cpus: eff.cpus,
        memory_mib: eff.memory_mib,
        min_memory_mib: Some(if dynamic_memory { eff.min_memory_mib } else { eff.memory_mib }),
        dynamic_memory,
        network: input.config.network,
        rosetta: input.config.rosetta,
        config_hash: boot_config_hash(input.config),
        mounts,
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

/// Validate that the active (or next prospective) generation's `vm.sock` fits
/// macOS's `sun_path` limit before downloading base images or allocating state.
pub(crate) fn validate_prospective_control_socket(
    paths: &SandboxPaths,
    state: &ActiveState,
) -> Result<PathBuf, SandboxError> {
    let dir = state.active_dir(paths).unwrap_or_else(|| paths.generation_dir(state.next_generation));
    SandboxPaths::validate_control_socket_path(&dir)
}

/// Validate persisted state, control-socket path length, existing disk, seed,
/// and boot paths before downloading images or stopping a running VM on restart.
pub(crate) fn preflight_active_state(
    paths: &SandboxPaths,
    state: &ActiveState,
    disk_gib: u64,
) -> Result<(), SandboxError> {
    crate::instance::validate_startable_state(state, paths)?;
    validate_prospective_control_socket(paths, state)?;
    if let Some(dir) = state.active_dir(paths) {
        crate::image::validate_launch_paths_readonly(&dir, Some(disk_gib))?;
    }
    Ok(())
}

pub(crate) fn inspect_effective_base_image_quick(paths: &SandboxPaths) -> ImageStatus {
    match inspect_base_image_quick(&paths.image_dir()) {
        ImageStatus::Missing(why) => match paths.legacy_image_dir().map(|l| inspect_base_image_quick(&l)) {
            Some(ImageStatus::Ready(layout)) => ImageStatus::Ready(layout),
            _ => ImageStatus::Missing(why),
        },
        other => other,
    }
}

pub(crate) fn canonicalize_and_validate_mounts(
    mounts: &[MountSpec],
    paths: &SandboxPaths,
) -> Result<Vec<MountSpec>, SandboxError> {
    crate::mounts::validate_pinned_mounts(mounts, paths)?;
    Ok(mounts.to_vec())
}

pub(crate) fn verify_running_identity(
    paths: &SandboxPaths,
    state: &ActiveState,
    dir: &Path,
    target: &CloneTarget,
    timeout: Duration,
) -> Result<crate::identity::PersistedSandboxIdentity, SandboxError> {
    let persisted = load_verified_clone_identity(paths, state, target)?;
    if !crate::identity::is_regular_disk_file(dir) {
        return Err(SandboxError::RecoveryRequired(crate::identity::MISSING_DISK_MSG.into()));
    }
    let reply = send_request(&SandboxPaths::control_socket_in(dir), &ControlRequest::Status, timeout)
        .map_err(|_| SandboxError::NotRunning("start sandbox before cloning a project".into()))?;
    if !crate::macos_locks::is_vm_lock_held_in(dir) {
        return Err(SandboxError::NotRunning("sandbox supervisor does not hold vm.lock; refusing clone".into()));
    }
    verify_live_clone_reply(&reply, state, target, &persisted).map(|()| persisted)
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

pub(crate) fn verify_live_clone_reply(
    reply: &ControlResponse,
    state: &ActiveState,
    target: &CloneTarget,
    persisted: &crate::identity::PersistedSandboxIdentity,
) -> Result<(), SandboxError> {
    check_clone_protocol_support(reply)?;
    if !reply.ok || reply.phase != "running" {
        return Err(SandboxError::NotRunning("sandbox VM is no longer running; refusing clone".into()));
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

fn check_clone_protocol_support(reply: &ControlResponse) -> Result<(), SandboxError> {
    if reply.protocol_version.unwrap_or(1) < 2 || reply.generation.is_none() {
        return Err(SandboxError::Config(
            "running sandbox supervisor does not enforce clone identity binding; restart sandbox before cloning".into(),
        ));
    }
    if reply.guest_protocol.unwrap_or(1) < 2 {
        return Err(SandboxError::Config(
            "running sandbox guest image does not support bounded project cloning; run Repair image and restart sandbox".into(),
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

pub(crate) fn parse_clone_reply(reply: ControlResponse) -> Result<CloneOutcome, SandboxError> {
    if !reply.ok {
        let raw = reply.error.unwrap_or_else(|| "clone into sandbox failed".into());
        let safe = yori_net::name::shown_lines(&raw).replace('\n', " ");
        return Err(SandboxError::HelperFailed(if safe.trim().is_empty() {
            "clone into sandbox failed".into()
        } else {
            safe
        }));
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
    std::io::Write::write_all(&mut file, bytes)
        .map_err(|e| SandboxError::Io(format!("write {}: {e}", path.display())))?;
    file.sync_all().map_err(|e| SandboxError::Io(format!("sync {}: {e}", path.display())))?;
    path.parent().map_or(Ok(()), crate::config::sync_dir)
}

pub(crate) use crate::macos_locks::{StopTarget, stop_all_generations_in, stop_state_supervisors, stop_supervisor_in};
pub(crate) use crate::reset_fs::remove_generation_files;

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
            active_disk_verified: old_key.is_some(),
            public_key: old_key,
            extra_public_keys: Vec::new(),
            sweep_generations: Vec::new(),
            sweep_identities: Default::default(),
            orphan_only: false,
            sweep_legacy: None,
            active_target: Some(crate::reset::ResetActiveTarget::from_state(&state)),
        });
        state.save(&paths.active_state_file())?;
    }
    if let Some(dir) = state.active_dir(paths) {
        let target = StopTarget { generation: state.active_generation, allow_legacy_v1: state.legacy_dir.is_some() };
        stop_supervisor_in(&dir, target, control_timeout)?;
        remove_generation_files(&dir, state.legacy_dir.is_some())?;
    }
    clear_reset_state(&mut state);
    state.save(&paths.active_state_file())
}

pub(crate) fn clear_reset_state(state: &mut ActiveState) {
    (state.active_generation, state.legacy_dir, state.intent, state.enrolled_public_key, state.format) =
        (None, None, None, None, crate::instance::InstanceFormat::LegacyDirectBoot);
}
