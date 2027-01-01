//! Helper discovery, readiness evaluation, and detached helper spawning for
//! macOS `yori-vm`.

pub use crate::clone_pack::MAX_CLONE_ARCHIVE_BYTES;
use crate::macos_locks::VmLockGuard;
use crate::provider::SandboxError;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

/// Override path to the `yori-vm` helper binary (for development and tests).
pub const YORI_VM_BIN_ENV: &str = "YORI_VM_BIN";

/// Locate the signed `yori-vm` supervisor binary beside the running daemon
/// executable, in the updater install directory, in `YORI_HOME/bin`, or via `YORI_VM_BIN`.
pub fn locate_helper_for(updater_dir: Option<&Path>, yori_home: &Path) -> Result<PathBuf, SandboxError> {
    if let Ok(explicit) = std::env::var(YORI_VM_BIN_ENV)
        && !explicit.is_empty()
    {
        let path = PathBuf::from(explicit);
        return is_executable_file(&path).then_some(path.clone()).ok_or_else(|| {
            SandboxError::HelperMissing(format!("{YORI_VM_BIN_ENV} is not an executable file: {}", path.display()))
        });
    }
    let exe_dir = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
    locate_helper_in_order(exe_dir.as_deref(), updater_dir, yori_home)
}

pub(crate) fn locate_helper_in_order(
    exe_dir: Option<&Path>,
    updater_dir: Option<&Path>,
    yori_home: &Path,
) -> Result<PathBuf, SandboxError> {
    let mut candidates = Vec::new();
    for dir in [exe_dir, updater_dir].into_iter().flatten() {
        candidates.extend([dir.join("yori-vm"), dir.join("yori-vm-macos-aarch64")]);
    }
    candidates.push(yori_home.join("bin/yori-vm"));
    if let Some(found) = candidates.into_iter().find(|p| is_executable_file(p)) {
        return Ok(found);
    }
    Err(SandboxError::HelperMissing(
        "yori-vm helper binary not found next to yori or in ~/.yori/bin/yori-vm; run 'yori update' to install the verified helper"
            .into(),
    ))
}

/// Locate `yori-vm` and verify it supports generation-pinned protocol v2.
pub(crate) fn locate_verified_helper_for(
    updater_dir: Option<&Path>,
    yori_home: &Path,
) -> Result<PathBuf, SandboxError> {
    let helper = locate_helper_for(updater_dir, yori_home)?;
    verify_helper_protocol(&helper)?;
    Ok(helper)
}

/// Verify that `helper` implements generation-pinned protocol v2 (`protocol-version >= 2`)
/// before stopping an existing healthy VM during restart or starting a new one.
pub(crate) fn verify_helper_protocol(helper: &Path) -> Result<(), SandboxError> {
    let mut child = Command::new(helper)
        .arg("protocol-version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| SandboxError::HelperFailed(format!("probe helper {}: {e}", helper.display())))?;
    let mut stdout = child.stdout.take();
    #[cfg(unix)]
    if let Some(out) = stdout.as_ref() {
        set_fd_nonblocking(out);
    }
    let mut buf = Vec::new();
    let status = wait_helper_probe(&mut child, stdout.as_mut(), &mut buf, helper)?;
    if let Some(out) = stdout.as_mut() {
        drain_probe_stdout(out, &mut buf);
    }
    let version = status.success().then(|| String::from_utf8_lossy(&buf).trim().parse::<u32>().ok()).flatten();
    if version.is_some_and(|v| v >= 2) {
        return Ok(());
    }
    Err(SandboxError::HelperFailed(format!(
        "sandbox helper {} is outdated (does not support generation-pinned protocol v2); update Yori to match",
        helper.display()
    )))
}

fn wait_helper_probe(
    child: &mut std::process::Child,
    mut stdout: Option<&mut std::process::ChildStdout>,
    buf: &mut Vec<u8>,
    helper: &Path,
) -> Result<std::process::ExitStatus, SandboxError> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(out) = stdout.as_deref_mut() {
            drain_probe_stdout(out, buf);
        }
        if let Some(st) = child.try_wait().map_err(|e| SandboxError::HelperFailed(format!("wait helper probe: {e}")))? {
            return Ok(st);
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(SandboxError::HelperFailed(format!(
                "timed out probing sandbox helper {}; update Yori to match",
                helper.display()
            )));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn drain_probe_stdout(out: &mut std::process::ChildStdout, buf: &mut Vec<u8>) {
    use std::io::Read as _;
    let mut chunk = [0u8; 64];
    while buf.len() < 64 {
        let cap = 64 - buf.len();
        match out.read(&mut chunk[..cap]) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

#[cfg(unix)]
fn set_fd_nonblocking(file: &impl std::os::unix::io::AsRawFd) {
    let fd = file.as_raw_fd();
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags != -1 {
            let _ = libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::CString::new(path.as_os_str().as_bytes())
            .is_ok_and(|c| unsafe { libc::access(c.as_ptr(), libc::X_OK) == 0 })
    }
    #[cfg(not(unix))]
    true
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
        let diag = read_bounded_startup_diag(&self.stderr_log, 1024);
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
    let stderr_file = open_startup_stderr_log(stderr_log)?;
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

fn open_startup_stderr_log(stderr_log: &Path) -> Result<fs::File, SandboxError> {
    let mut err_opts = fs::OpenOptions::new();
    err_opts.create(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        err_opts.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file =
        err_opts.open(stderr_log).map_err(|e| SandboxError::Io(format!("open {}: {e}", stderr_log.display())))?;
    let meta = file.metadata().map_err(|e| SandboxError::Io(format!("stat {}: {e}", stderr_log.display())))?;
    if !meta.is_file() {
        return Err(SandboxError::Config(format!("startup log {} is not a regular file", stderr_log.display())));
    }
    file.set_len(0).map_err(|e| SandboxError::Io(format!("truncate {}: {e}", stderr_log.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
        if flags != -1 && (flags & libc::O_NONBLOCK) != 0 {
            let _ = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFL, flags & !libc::O_NONBLOCK) };
        }
    }
    Ok(file)
}

pub(crate) fn read_bounded_startup_diag(path: &Path, max_bytes: u64) -> String {
    use std::io::Read as _;
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let Ok(file) = opts.open(path) else { return String::new() };
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return String::new();
    }
    let mut buf = Vec::with_capacity(max_bytes.min(4096) as usize);
    let _ = file.take(max_bytes).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).trim().to_string()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn startup_stderr_log_rejects_fifo_and_symlink_without_blocking() {
        let root = std::env::temp_dir().join(format!("yori-sb-stderr-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let fifo = root.join("startup.err");
        let c_fifo = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
        // Rejects FIFO with no reader without blocking.
        assert!(open_startup_stderr_log(&fifo).is_err());
        // Rejects FIFO even when a reader holds it open.
        let mut rd = fs::OpenOptions::new();
        rd.read(true);
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut rd, libc::O_NONBLOCK);
        let _reader = rd.open(&fifo).unwrap();
        assert!(matches!(open_startup_stderr_log(&fifo), Err(SandboxError::Config(_))));
        drop(_reader);
        fs::remove_file(&fifo).unwrap();

        let target = root.join("victim");
        fs::write(&target, b"keep").unwrap();
        std::os::unix::fs::symlink(&target, &fifo).unwrap();
        assert!(open_startup_stderr_log(&fifo).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        let _ = fs::remove_dir_all(&root);
    }
}
