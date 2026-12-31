//! Process discovery, instance/VM locking, and detached helper spawning for
//! macOS `yori-vm`.

pub use crate::clone_pack::MAX_CLONE_ARCHIVE_BYTES;
use crate::image::create_private_dir;
use crate::protocol::{ControlRequest, send_request};
use crate::provider::SandboxError;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

/// Override path to the `yori-vm` helper binary (for development and tests).
pub const YORI_VM_BIN_ENV: &str = "YORI_VM_BIN";

/// Exclusive `flock` guard held across start/stop/reset to prevent concurrent
/// supervisor launches or socket races.
pub(crate) struct InstanceLock {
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

pub(crate) fn acquire_instance_lock_in(dir: &Path) -> Result<InstanceLock, SandboxError> {
    create_private_dir(dir)?;
    let lock_path = dir.join("sandbox.lock");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| SandboxError::Io(format!("open {}: {e}", lock_path.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        // SAFETY: `file` is a valid open descriptor; `flock` blocks until lock acquired.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(SandboxError::Io(format!("lock {}: {}", lock_path.display(), std::io::Error::last_os_error())));
        }
    }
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
        use std::os::unix::io::AsRawFd;
        let file = match fs::OpenOptions::new().read(true).write(true).open(&lock_path) {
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
    send_request(sock, &ControlRequest::Status, Duration::from_millis(500)).is_err()
}

/// Locate the signed `yori-vm` supervisor binary beside the daemon's own
/// install directory, in `YORI_HOME/bin`, or via `YORI_VM_BIN`.
pub fn locate_helper_for(updater_dir: Option<&Path>, yori_home: &Path) -> Result<PathBuf, SandboxError> {
    if let Ok(explicit) = std::env::var(YORI_VM_BIN_ENV) {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Ok(path);
        }
    }
    let mut candidates = Vec::new();
    if let Some(dir) = updater_dir {
        candidates.push(dir.join("yori-vm"));
        candidates.push(dir.join("yori-vm-macos-aarch64"));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("yori-vm"));
        candidates.push(dir.join("yori-vm-macos-aarch64"));
    }
    candidates.push(yori_home.join("bin/yori-vm"));
    if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
        return Ok(found);
    }
    Err(SandboxError::HelperMissing(
        "yori-vm helper binary not found next to yori or in ~/.yori/bin/yori-vm; run 'yori update' to install the verified helper"
            .into(),
    ))
}

enum ChildState {
    Running(std::process::Child),
    Exited(i32),
}

pub(crate) struct SpawnedHelper {
    pid: u32,
    child: std::sync::Mutex<ChildState>,
    stderr_log: PathBuf,
}

impl SpawnedHelper {
    pub(crate) fn pid(&self) -> u32 {
        self.pid
    }

    pub(crate) fn early_exit_error(&self) -> Option<String> {
        let code = self.poll_exit_code()?;
        let diag = fs::read(&self.stderr_log)
            .ok()
            .map(|b| String::from_utf8_lossy(&b[..b.len().min(1024)]).trim().to_string())
            .unwrap_or_default();
        if diag.is_empty() {
            Some(format!("sandbox supervisor exited early (code {code})"))
        } else {
            Some(format!("sandbox supervisor exited early (code {code}): {diag}"))
        }
    }

    fn poll_exit_code(&self) -> Option<i32> {
        let mut guard = self.child.lock().unwrap();
        match &mut *guard {
            ChildState::Exited(code) => Some(*code),
            ChildState::Running(child) => match child.try_wait() {
                Ok(Some(status)) => {
                    let code = status.code().unwrap_or(-1);
                    *guard = ChildState::Exited(code);
                    Some(code)
                }
                Ok(None) | Err(_) => None,
            },
        }
    }

    /// Hand a ready, detached supervisor `Child` to a background reaper thread
    /// so it never becomes a zombie if it stops later while the daemon runs.
    pub(crate) fn detach(self) {
        if let Ok(ChildState::Running(mut child)) = self.child.into_inner() {
            let _ = thread::Builder::new().name("yori-vm-reaper".into()).spawn(move || {
                let _ = child.wait();
            });
        }
    }

    /// Terminate and reap this newly spawned supervisor under the single
    /// `child` mutex so reaping can never race with `SIGTERM`/`SIGKILL` or
    /// allow PID reuse.
    pub(crate) fn terminate_if_running(&self) {
        let mut guard = self.child.lock().unwrap();
        let ChildState::Running(child) = &mut *guard else { return };
        if let Ok(Some(status)) = child.try_wait() {
            *guard = ChildState::Exited(status.code().unwrap_or(-1));
            return;
        }
        #[cfg(unix)]
        {
            // SAFETY: We exclusively own `Child` and have not reaped it yet, so
            // `child.id()` is guaranteed to refer to this process (no PID reuse).
            let _ = unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if let Ok(Some(status)) = child.try_wait() {
                *guard = ChildState::Exited(status.code().unwrap_or(-1));
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
        let _ = child.kill();
        let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
        *guard = ChildState::Exited(code);
    }
}

pub(crate) fn evaluate_ready_reply(
    paths: &crate::config::SandboxPaths,
    state: &crate::instance::ActiveState,
    reply: &crate::protocol::ControlResponse,
    (spawned_pid, child_exited): (Option<u32>, bool),
) -> Option<Result<crate::provider::SandboxStatus, SandboxError>> {
    let is_ours = spawned_pid.is_some_and(|pid| reply.pid == Some(pid));
    if is_ours && (reply.generation.is_none() || reply.protocol_version.unwrap_or(1) < 2) {
        return Some(Err(SandboxError::HelperFailed(
            "installed yori-vm helper is outdated (missing generation support); run 'yori update' to upgrade yori-vm"
                .into(),
        )));
    }
    if !crate::macos_runtime::supervisor_matches_state(reply, state) {
        return None;
    }
    if reply.phase == "running" && reply.endpoint().is_some() && (spawned_pid.is_none() || is_ours || child_exited) {
        let mut status = crate::macos_runtime::status_from_reply(paths, state, reply);
        status.spawned_new = is_ours;
        return Some(Ok(status));
    }
    if reply.phase == "error" && (spawned_pid.is_none() || is_ours) {
        return Some(Err(SandboxError::HelperFailed(
            reply.error.clone().unwrap_or_else(|| "sandbox failed during boot".into()),
        )));
    }
    None
}

pub(crate) fn spawn_detached_helper(
    helper: &Path,
    launch_path: &Path,
    stderr_log: &Path,
    vm_lock: Option<VmLockGuard>,
) -> Result<SpawnedHelper, SandboxError> {
    let mut err_opts = fs::OpenOptions::new();
    err_opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        err_opts.mode(0o600);
    }
    let stderr_file =
        err_opts.open(stderr_log).map_err(|e| SandboxError::Io(format!("open {}: {e}", stderr_log.display())))?;
    let mut cmd = Command::new(helper);
    cmd.args(["run", "--launch"])
        .arg(launch_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let inherit_fd = vm_lock.as_ref().map(VmLockGuard::raw_fd);
        if let Some(fd) = inherit_fd {
            cmd.env("YORI_VM_LOCK_FD", fd.to_string());
        } else {
            cmd.env_remove("YORI_VM_LOCK_FD");
        }
        // SAFETY: `setsid()` and `fcntl(F_SETFD)` are async-signal-safe. Clearing
        // `FD_CLOEXEC` only in the child hands the already-held `vm.lock` flock to
        // `yori-vm` with zero unlocked gap.
        unsafe {
            cmd.pre_exec(move || {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                if let Some(fd) = inherit_fd
                    && libc::fcntl(fd, libc::F_SETFD, 0) == -1
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    let child = cmd.spawn().map_err(|e| SandboxError::HelperFailed(format!("launch {}: {e}", helper.display())))?;
    if let Some(guard) = vm_lock {
        guard.finish_handoff();
    }
    let pid = child.id();
    Ok(SpawnedHelper {
        pid,
        child: std::sync::Mutex::new(ChildState::Running(child)),
        stderr_log: stderr_log.to_path_buf(),
    })
}
