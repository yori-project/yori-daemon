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
    Err(SandboxError::HelperMissing("yori-vm helper binary not found next to yori or in ~/.yori/bin/yori-vm".into()))
}

pub(crate) struct SpawnedHelper {
    pid: u32,
    exit_code: std::sync::Arc<std::sync::Mutex<Option<i32>>>,
    stderr_log: PathBuf,
}

impl SpawnedHelper {
    pub(crate) fn early_exit_error(&self) -> Option<String> {
        let code = (*self.exit_code.lock().unwrap())?;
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

    /// Terminate this newly spawned supervisor if it has not already exited,
    /// using the reaper-guarded PID so a failed fresh boot never leaves an
    /// orphan VM running.
    pub(crate) fn terminate_if_running(&self) {
        if self.exit_code.lock().unwrap().is_some() {
            return;
        }
        #[cfg(unix)]
        {
            // SAFETY: `self.pid` has not been reaped yet (`exit_code` is `None`
            // while the reaper thread holds `Child`), so the PID cannot be reused.
            let _ = unsafe { libc::kill(self.pid as libc::pid_t, libc::SIGTERM) };
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                if self.exit_code.lock().unwrap().is_some() {
                    return;
                }
                thread::sleep(Duration::from_millis(100));
            }
            if self.exit_code.lock().unwrap().is_none() {
                let _ = unsafe { libc::kill(self.pid as libc::pid_t, libc::SIGKILL) };
            }
        }
    }
}

pub(crate) fn spawn_detached_helper(
    helper: &Path,
    launch_path: &Path,
    stderr_log: &Path,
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
        // SAFETY: `setsid()` is async-signal-safe and detaches `yori-vm` into
        // its own session so restarting `yori-daemon` keeps the VM alive.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    let mut child = cmd.spawn().map_err(|e| SandboxError::HelperFailed(format!("launch {}: {e}", helper.display())))?;
    let pid = child.id();
    let exit_code = std::sync::Arc::new(std::sync::Mutex::new(None));
    let slot = exit_code.clone();
    let _ = thread::Builder::new().name("yori-vm-reaper".into()).spawn(move || {
        let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
        *slot.lock().unwrap() = Some(code);
    });
    Ok(SpawnedHelper { pid, exit_code, stderr_log: stderr_log.to_path_buf() })
}
