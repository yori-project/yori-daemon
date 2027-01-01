//! Exclusive `flock`-based instance and per-generation VM locking plus
//! liveness probing for macOS `yori-vm`.

use crate::config::SandboxPaths;
use crate::image::create_private_dir;
use crate::protocol::{ControlRequest, send_request};
use crate::provider::SandboxError;
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

pub(crate) const INSTANCE_LOCK_TIMEOUT: Duration = Duration::from_secs(30);

/// Exclusive `flock` guard held across start/stop/reset to prevent concurrent
/// supervisor launches or socket races.
pub struct InstanceLock {
    _file: fs::File,
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            // Unlock explicitly before close so a concurrent sibling-thread fork()
            // between acquire and execve cannot briefly keep the flock alive.
            unsafe {
                libc::flock(self._file.as_raw_fd(), libc::LOCK_UN);
            }
        }
    }
}

pub(crate) fn acquire_instance_lock_cancellable(
    dir: &Path,
    cancelled: &AtomicBool,
    timeout: Duration,
) -> Result<InstanceLock, SandboxError> {
    crate::reset_fs::ensure_unredirected_native_instance_root(dir)?;
    create_private_dir(dir)?;
    let lock_path = dir.join("sandbox.lock");
    let mut opts = fs::OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts.open(&lock_path).map_err(|e| SandboxError::Io(format!("open {}: {e}", lock_path.display())))?;
    #[cfg(unix)]
    crate::image_lock::lock_file_cancellable(
        &file,
        &lock_path,
        cancelled,
        timeout,
        "timed out waiting for another sandbox operation to finish",
    )?;
    #[cfg(not(unix))]
    let _ = (cancelled, timeout);
    Ok(InstanceLock { _file: file })
}

/// Tri-state inspection result for a generation's `vm.lock` file so callers
/// distinguish an unlocked VM from a running one or an inspect error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum VmLockState {
    Unlocked,
    Held,
    Unknown(String),
}

pub(crate) fn vm_lock_state_in(dir: &Path) -> VmLockState {
    let lock_path = dir.join("vm.lock");
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::io::AsRawFd;
        let file = match fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW).open(&lock_path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return VmLockState::Unlocked,
            Err(e) => return VmLockState::Unknown(format!("open {}: {e}", lock_path.display())),
        };
        // SAFETY: `file` is valid; non-blocking probe returns `EWOULDBLOCK` if held.
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            let _ = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
            VmLockState::Unlocked
        } else {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::WouldBlock {
                VmLockState::Held
            } else {
                VmLockState::Unknown(format!("probe {}: {err}", lock_path.display()))
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = lock_path;
        VmLockState::Unlocked
    }
}

/// Exclusive `flock` guard held across destructive generation cleanup or
/// supervisor launch handoff so no concurrent launcher can touch `disk.img`,
/// `seed/`, or `launch.json` while `vm.lock` is held.
pub(crate) struct VmLockGuard {
    _file: fs::File,
    unlock_on_drop: bool,
}

impl VmLockGuard {
    #[cfg(unix)]
    pub(crate) fn raw_fd(&self) -> std::os::unix::io::RawFd {
        use std::os::unix::io::AsRawFd;
        self._file.as_raw_fd()
    }

    /// Drop the parent's descriptor WITHOUT unlocking the underlying open file
    /// description because a spawned child has already inherited it.
    pub(crate) fn finish_handoff(mut self) {
        self.unlock_on_drop = false;
    }
}

impl Drop for VmLockGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if self.unlock_on_drop {
            use std::os::unix::io::AsRawFd;
            // Unlock explicitly before close so a concurrent sibling-thread fork()
            // between acquire and execve cannot briefly keep the flock alive.
            unsafe {
                libc::flock(self._file.as_raw_fd(), libc::LOCK_UN);
            }
        }
    }
}

pub(crate) fn acquire_vm_lock_nonblocking_in(dir: &Path) -> Result<Option<VmLockGuard>, SandboxError> {
    if !dir.exists() {
        return Ok(None);
    }
    let lock_path = dir.join("vm.lock");
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::io::AsRawFd;
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&lock_path)
            .map_err(|e| {
                SandboxError::HelperFailed(format!("cannot verify sandbox VM lock before wiping disk: {e}"))
            })?;
        // SAFETY: `file` is a valid descriptor; non-blocking exclusive flock fails with EWOULDBLOCK if held.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Some(VmLockGuard { _file: file, unlock_on_drop: true }));
        }
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::WouldBlock {
            return Err(SandboxError::HelperFailed("sandbox VM is still running; stop before wiping disk".into()));
        }
        Err(SandboxError::HelperFailed(format!("cannot verify sandbox VM lock before wiping disk: {err}")))
    }
    #[cfg(not(unix))]
    {
        let _ = lock_path;
        Ok(None)
    }
}

pub(crate) fn is_vm_lock_held_in(dir: &Path) -> bool {
    matches!(vm_lock_state_in(dir), VmLockState::Held)
}

pub(crate) fn is_terminated(pid: Option<u32>, sock: &Path, dir: &Path) -> bool {
    if vm_lock_state_in(dir) != VmLockState::Unlocked {
        return false;
    }
    if let Some(p) = pid {
        #[cfg(unix)]
        {
            // SAFETY: signal 0 only checks process existence without delivering a signal.
            let alive = unsafe { libc::kill(p as libc::pid_t, 0) } == 0
                || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
            if alive {
                return false;
            }
        }
        #[cfg(not(unix))]
        let _ = p;
    }
    crate::reset_fs::probe_control_socket_dead(sock).unwrap_or(false)
}

/// Expected supervisor identity verified before sending `ControlRequest::Stop`.
#[derive(Clone, Copy)]
pub(crate) struct StopTarget {
    pub generation: Option<u64>,
    pub allow_legacy_v1: bool,
}

pub(crate) fn verify_control_socket_path(sock: &Path) -> Result<bool, SandboxError> {
    match fs::symlink_metadata(sock) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(SandboxError::Io(format!("inspect control socket {}: {e}", sock.display()))),
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(SandboxError::Config(format!(
                    "refusing to use symlinked control socket {}",
                    sock.display()
                )));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::FileTypeExt as _;
                if !meta.file_type().is_socket() {
                    return Err(SandboxError::Config(format!(
                        "refusing to use non-socket control path {}",
                        sock.display()
                    )));
                }
            }
            Ok(true)
        }
    }
}

fn reply_matches_stop_target(reply: &crate::protocol::ControlResponse, target: StopTarget) -> bool {
    if let Some(live_gen) = reply.generation {
        return target.generation == Some(live_gen);
    }
    target.allow_legacy_v1 && reply.protocol_version.unwrap_or(1) < 2
}

fn ensure_unredirected_stop_dir(dir: &Path, allow_legacy_v1: bool) -> Result<bool, SandboxError> {
    if allow_legacy_v1 {
        crate::migration::ensure_unredirected_legacy_dir(dir)
    } else {
        crate::reset_fs::ensure_unredirected_native_gen_dir(dir)
    }
}

pub(crate) fn stop_supervisor_in(
    dir: &Path,
    target: StopTarget,
    control_timeout: Duration,
) -> Result<crate::provider::SandboxStatus, SandboxError> {
    if !ensure_unredirected_stop_dir(dir, target.allow_legacy_v1)? {
        return Ok(crate::provider::SandboxStatus::off());
    }
    let sock = SandboxPaths::control_socket_in(dir);
    let sock_present = verify_control_socket_path(&sock)?;
    match vm_lock_state_in(dir) {
        VmLockState::Unlocked if !sock_present => return Ok(crate::provider::SandboxStatus::off()),
        VmLockState::Unlocked => {
            if crate::reset_fs::probe_control_socket_dead(&sock)? {
                let _ = fs::remove_file(&sock);
                return Ok(crate::provider::SandboxStatus::off());
            }
            // Socket is still answering despite an unlocked/replaced vm.lock: fall through to Stop!
        }
        VmLockState::Unknown(why) => return Err(SandboxError::HelperFailed(format!("cannot verify vm.lock: {why}"))),
        VmLockState::Held if !sock_present => {
            return Err(SandboxError::HelperFailed("supervisor holds vm.lock without control socket".into()));
        }
        VmLockState::Held => {}
    }
    let status = send_request(&sock, &ControlRequest::Status, control_timeout)?;
    if !reply_matches_stop_target(&status, target) {
        return Err(SandboxError::HelperFailed(
            "control socket supervisor does not match target sandbox generation; refusing Stop".into(),
        ));
    }
    let reply = send_request(&sock, &ControlRequest::Stop, control_timeout)?;
    wait_for_supervisor_stop(dir, &sock, reply.pid.filter(|&p| p > 0))
}

fn wait_for_supervisor_stop(
    dir: &Path,
    sock: &Path,
    pid: Option<u32>,
) -> Result<crate::provider::SandboxStatus, SandboxError> {
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < deadline {
        if is_terminated(pid, sock, dir) {
            let _ = fs::remove_file(sock);
            return Ok(crate::provider::SandboxStatus::off());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Err(SandboxError::HelperFailed("sandbox VM did not terminate within 15 s; keeping control socket intact".into()))
}

pub(crate) fn stop_state_supervisors(
    paths: &SandboxPaths,
    state: &crate::instance::ActiveState,
    control_timeout: Duration,
) -> Result<(), SandboxError> {
    if let Some(dir) = state.active_dir(paths) {
        let target = StopTarget { generation: state.active_generation, allow_legacy_v1: state.legacy_dir.is_some() };
        stop_supervisor_in(&dir, target, control_timeout)?;
    }
    for gen_id in crate::reset::stop_extra_generations(state, paths)? {
        let target = StopTarget { generation: Some(gen_id), allow_legacy_v1: false };
        stop_supervisor_in(&paths.generation_dir(gen_id), target, control_timeout)?;
    }
    stop_non_active_legacy_if_needed(paths, state, control_timeout)
}

fn stop_non_active_legacy_if_needed(
    paths: &SandboxPaths,
    state: &crate::instance::ActiveState,
    control_timeout: Duration,
) -> Result<(), SandboxError> {
    if state.legacy_dir.is_some() {
        return Ok(());
    }
    let legacy_dir = match &state.intent {
        Some(crate::instance::LifecycleIntent::Resetting { sweep_legacy: None, .. }) => return Ok(()),
        Some(crate::instance::LifecycleIntent::Resetting { sweep_legacy: Some(target), .. }) => {
            if paths.legacy_instance_dir().as_deref() != Some(target.dir.as_path()) {
                return Err(SandboxError::RecoveryRequired(
                    "swept legacy sandbox directory does not match current YORI_APP_HOME; inspect active.json before resetting"
                        .into(),
                ));
            }
            crate::migration::inspect_non_active_legacy_dir(paths)?
        }
        _ => crate::migration::inspect_non_active_legacy_dir(paths)?,
    };
    if let Some(dir) = legacy_dir {
        stop_supervisor_in(&dir, StopTarget { generation: Some(1), allow_legacy_v1: true }, control_timeout)?;
    }
    Ok(())
}

pub(crate) fn stop_all_generations_in(paths: &SandboxPaths, control_timeout: Duration) -> Result<(), SandboxError> {
    for gen_id in crate::instance::try_find_existing_generations(&paths.instance_root())? {
        let target = StopTarget { generation: Some(gen_id), allow_legacy_v1: false };
        stop_supervisor_in(&paths.generation_dir(gen_id), target, control_timeout)?;
    }
    if let Some(legacy_dir) = crate::migration::detect_legacy_instance(paths, is_vm_lock_held_in)? {
        let target = StopTarget { generation: Some(1), allow_legacy_v1: true };
        stop_supervisor_in(&legacy_dir, target, control_timeout)?;
    }
    Ok(())
}

/// Reject starting a new VM while any non-active native generation or legacy
/// instance directory still holds (or has an unverifiable) `vm.lock`.
pub(crate) fn check_no_other_live_generations(
    state: &crate::instance::ActiveState,
    paths: &SandboxPaths,
) -> Result<(), SandboxError> {
    let active_gen = if state.legacy_dir.is_none() { state.active_generation } else { None };
    for gen_id in crate::instance::try_find_existing_generations(&paths.instance_root())? {
        if active_gen == Some(gen_id) {
            continue;
        }
        check_vm_lock_unlocked(&paths.generation_dir(gen_id), &format!("sandbox generation gen-{gen_id}"))?;
    }
    if state.legacy_dir.is_none()
        && let Some(legacy_dir) = crate::migration::inspect_non_active_legacy_dir(paths)
            .map_err(|e| SandboxError::RecoveryRequired(format!("cannot verify legacy sandbox instance: {e}")))?
    {
        check_vm_lock_unlocked(&legacy_dir, "legacy sandbox instance")?;
    }
    Ok(())
}

fn check_vm_lock_unlocked(dir: &Path, label: &str) -> Result<(), SandboxError> {
    match vm_lock_state_in(dir) {
        VmLockState::Unlocked => crate::reset_fs::ensure_no_live_control_socket(dir).map_err(|err| {
            SandboxError::RecoveryRequired(format!(
                "{label} still has an active or unverifiable control socket ({err}); run Stop or Reset disk before starting a new VM"
            ))
        }),
        VmLockState::Held => Err(SandboxError::RecoveryRequired(format!(
            "{label} is still running; run Stop or Reset disk before starting a new VM"
        ))),
        VmLockState::Unknown(why) => Err(SandboxError::RecoveryRequired(format!(
            "cannot verify whether {label} is still running ({why}); run Stop or Reset disk before starting"
        ))),
    }
}
