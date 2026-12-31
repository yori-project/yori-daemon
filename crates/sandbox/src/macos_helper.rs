//! Process discovery, instance/VM locking, detached helper spawning, and
//! size-bounded host project archive packaging for macOS `yori-vm`.

use crate::image::create_private_dir;
use crate::protocol::{ControlRequest, send_request};
use crate::provider::SandboxError;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

static CLONE_SEQ: AtomicU64 = AtomicU64::new(0);
use std::time::Duration;

/// Override path to the `yori-vm` helper binary (for development and tests).
pub const YORI_VM_BIN_ENV: &str = "YORI_VM_BIN";

/// Hard upper bound on cloned project archives (2 GiB).
pub const MAX_CLONE_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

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
        // SAFETY: `file` is open and valid for the duration of the `flock` call.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(SandboxError::Io(format!("lock {}: {}", lock_path.display(), std::io::Error::last_os_error())));
        }
    }
    Ok(InstanceLock { _file: file })
}

/// Result of non-blocking `vm.lock` inspection in an instance directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VmLockState {
    /// Lock file is absent or unlocked (confirmed no live supervisor).
    Unlocked,
    /// A live supervisor currently holds the exclusive lock.
    Held,
    /// Lock inspection failed (e.g. permission denied); supervisor state is unknown.
    Unknown(String),
}

/// Non-blocking check for whether a live `yori-vm` supervisor holds `vm.lock` in `dir`.
pub fn vm_lock_state_in(dir: &Path) -> VmLockState {
    let lock_path = dir.join("vm.lock");
    let file = match fs::OpenOptions::new().read(true).write(true).open(&lock_path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return VmLockState::Unlocked,
        Err(e) => return VmLockState::Unknown(format!("inspect {}: {e}", lock_path.display())),
    };
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        // SAFETY: `file` is open and valid for the duration of the `flock` call.
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            let raw = err.raw_os_error();
            if raw == Some(libc::EWOULDBLOCK) || raw == Some(libc::EAGAIN) {
                return VmLockState::Held;
            }
            return VmLockState::Unknown(format!("flock {}: {err}", lock_path.display()));
        }
        // SAFETY: `file` holds the lock we just acquired; release before closing.
        let _ = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
        VmLockState::Unlocked
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        VmLockState::Unlocked
    }
}

/// Convenience wrapper for legacy migration checks where only confirmed live locks trigger adoption.
pub fn is_vm_lock_held_in(dir: &Path) -> bool {
    matches!(vm_lock_state_in(dir), VmLockState::Held)
}

pub(crate) fn is_terminated(pid: Option<u32>, sock: &Path, dir: &Path) -> bool {
    if !matches!(vm_lock_state_in(dir), VmLockState::Unlocked) {
        return false;
    }
    #[cfg(unix)]
    if let Some(p) = pid {
        // SAFETY: `kill(pid, 0)` only checks process existence without sending a signal.
        let rc = unsafe { libc::kill(p as libc::pid_t, 0) };
        if rc == 0 {
            return false;
        }
        let err = std::io::Error::last_os_error();
        return err.raw_os_error() == Some(libc::ESRCH);
    }
    !sock.exists() || send_request(sock, &ControlRequest::Status, Duration::from_millis(500)).is_err()
}

/// Locate the `yori-vm` binary: `YORI_VM_BIN`, sibling of `current_exe()`,
/// sibling of `updater_dir` (covers in-place daemon restarts running from
/// `YORI_HOME/builds/<build>/yori`), then `YORI_HOME/bin/yori-vm`.
pub fn locate_helper_for(updater_dir: Option<&Path>, yori_home: &Path) -> Result<PathBuf, SandboxError> {
    if let Some(env_bin) = std::env::var_os(YORI_VM_BIN_ENV).filter(|v| !v.is_empty()) {
        let p = PathBuf::from(env_bin);
        if p.is_file() {
            return Ok(p);
        }
        return Err(SandboxError::HelperMissing(format!("{YORI_VM_BIN_ENV} points to missing binary {}", p.display())));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("yori-vm");
        if sibling.is_file() {
            return Ok(sibling);
        }
    }
    if let Some(dir) = updater_dir {
        let beside_updater = dir.join("yori-vm");
        if beside_updater.is_file() {
            return Ok(beside_updater);
        }
    }
    let home_bin = yori_home.join("bin").join("yori-vm");
    if home_bin.is_file() {
        return Ok(home_bin);
    }
    Err(SandboxError::HelperMissing(
        "yori-vm helper binary not found beside yori (set YORI_VM_BIN for local builds)".into(),
    ))
}

pub(crate) fn spawn_detached_helper(helper: &Path, launch_path: &Path) -> Result<(), SandboxError> {
    let mut cmd = Command::new(helper);
    cmd.arg("run").arg("--launch").arg(launch_path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());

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
    let _ = thread::Builder::new().name("yori-vm-reaper".into()).spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Open a canonicalized, validated project source directory with `O_NOFOLLOW`
/// and `O_DIRECTORY` on Unix, verifying that the opened file descriptor still
/// resolves to `canonical` (preventing TOCTOU symlink swaps before export).
pub(crate) fn open_verified_source_dir(canonical: &Path) -> Result<fs::File, SandboxError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(canonical)
            .map_err(|e| SandboxError::Config(format!("open source folder {}: {e}", canonical.display())))?;
        let actual = fd_real_path(&file)?;
        if actual != canonical {
            return Err(SandboxError::Config(format!(
                "source folder {} changed during validation; refusing to clone",
                canonical.display()
            )));
        }
        Ok(file)
    }
    #[cfg(not(unix))]
    {
        fs::File::open(canonical)
            .map_err(|e| SandboxError::Config(format!("open source folder {}: {e}", canonical.display())))
    }
}

#[cfg(unix)]
fn fd_real_path(file: &fs::File) -> Result<PathBuf, SandboxError> {
    use std::os::unix::io::AsRawFd;
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let mut buf = [0u8; libc::PATH_MAX as usize];
        // SAFETY: `F_GETPATH` writes a NUL-terminated path into `buf` of size `PATH_MAX`.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) } == -1 {
            return Err(SandboxError::Io(format!("resolve source fd path: {}", std::io::Error::last_os_error())));
        }
        let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let path = std::ffi::OsStr::from_bytes(&buf[..len]);
        return fs::canonicalize(Path::new(path))
            .map_err(|e| SandboxError::Io(format!("canonicalize source fd path: {e}")));
    }
    #[cfg(not(target_os = "macos"))]
    {
        let link = format!("/proc/self/fd/{}", file.as_raw_fd());
        fs::canonicalize(&link).map_err(|e| SandboxError::Io(format!("resolve source fd path: {e}")))
    }
}

#[cfg(unix)]
fn dir_has_git(dir: &fs::File) -> bool {
    use std::os::unix::io::AsRawFd;
    let name = c".git";
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `dir` is a valid directory fd and `name` is a static NUL-terminated C string.
    unsafe { libc::fstatat(dir.as_raw_fd(), name.as_ptr(), stat.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) == 0 }
}

/// Package a verified host project directory handle into either a `git bundle`
/// (preserving full git history cleanly) or a `.tar.gz` archive (for plain
/// folders), enforcing [`MAX_CLONE_ARCHIVE_BYTES`] incrementally while
/// streaming child stdout so oversized repos/worktrees never fill host disk.
pub(crate) fn package_host_project(
    source_dir: &fs::File,
    host_folder: &Path,
    staging_dir: &Path,
    project_name: &str,
) -> Result<(PathBuf, bool), SandboxError> {
    let seq = CLONE_SEQ.fetch_add(1, Ordering::Relaxed);
    let stamp = format!("{}-{seq}", std::process::id());
    #[cfg(unix)]
    let is_git = dir_has_git(source_dir);
    #[cfg(not(unix))]
    let is_git = host_folder.join(".git").exists();
    if is_git {
        let bundle = staging_dir.join(format!("{project_name}-{stamp}.bundle"));
        let mut cmd = Command::new("git");
        cmd.args(["bundle", "create", "-", "--all"]);
        stream_command_bounded(&mut cmd, Some(source_dir), &bundle, MAX_CLONE_ARCHIVE_BYTES).map_err(|e| match e {
            SandboxError::Config(_) => e,
            other => SandboxError::Io(format!(
                "git bundle failed for '{}' (make at least one commit before cloning into sandbox): {other}",
                host_folder.display()
            )),
        })?;
        return Ok((bundle, true));
    }

    let archive = staging_dir.join(format!("{project_name}-{stamp}.tar.gz"));
    let mut cmd = Command::new("tar");
    cmd.args(["-czf", "-", "."]);
    stream_command_bounded(&mut cmd, Some(source_dir), &archive, MAX_CLONE_ARCHIVE_BYTES)?;
    Ok((archive, false))
}

fn stream_command_bounded(
    cmd: &mut Command,
    work_dir: Option<&fs::File>,
    dst: &Path,
    limit: u64,
) -> Result<(), SandboxError> {
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        use std::os::unix::process::CommandExt;
        // Isolate archive helper and child processes (e.g. `git-pack-objects`)
        // into their own process group so aborting terminates the entire tree.
        cmd.process_group(0);
        if let Some(dir) = work_dir {
            let dir_fd = dir.as_raw_fd();
            // SAFETY: `fchdir` is async-signal-safe and binds the child to the
            // already-opened verified source directory fd without re-resolving paths.
            unsafe {
                cmd.pre_exec(move || {
                    if libc::fchdir(dir_fd) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
    }
    #[cfg(not(unix))]
    let _ = work_dir;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| SandboxError::Io(format!("spawn archive helper: {e}")))?;
    let mut stdout = child.stdout.take().ok_or_else(|| SandboxError::Io("missing archive stdout".into()))?;
    let stderr_handle = child.stderr.take().map(|err| thread::spawn(move || drain_bounded_stderr(err, 8192)));
    if let Err(err) = copy_stream_bounded(&mut stdout, dst, limit) {
        // Close stdout BEFORE killing/joining stderr so subprocesses writing
        // to the pipe (like `git-pack-objects`) unblock immediately.
        drop(stdout);
        kill_process_tree(&mut child);
        let _ = child.wait();
        if let Some(h) = stderr_handle {
            let _ = h.join();
        }
        let _ = fs::remove_file(dst);
        return Err(err);
    }
    drop(stdout);
    let status = child.wait().map_err(|e| SandboxError::Io(format!("wait archive helper: {e}")))?;
    let detail = stderr_handle.and_then(|h| h.join().ok()).unwrap_or_default();
    if !status.success() {
        let _ = fs::remove_file(dst);
        return Err(SandboxError::Io(if detail.is_empty() { "archive command failed".into() } else { detail }));
    }
    Ok(())
}

fn kill_process_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let pgid = child.id() as libc::pid_t;
        if pgid > 0 {
            // SAFETY: `child` was spawned with `process_group(0)` so `-pgid` targets only its tree.
            unsafe { libc::kill(-pgid, libc::SIGKILL) };
        }
    }
    let _ = child.kill();
}

fn drain_bounded_stderr(mut stderr: impl std::io::Read, max_keep: usize) -> String {
    let mut kept = Vec::new();
    let mut buf = [0u8; 4096];
    while let Ok(n) = stderr.read(&mut buf) {
        if n == 0 {
            break;
        }
        let room = max_keep.saturating_sub(kept.len());
        if room > 0 {
            kept.extend_from_slice(&buf[..n.min(room)]);
        }
    }
    String::from_utf8_lossy(&kept).trim().to_string()
}

fn copy_stream_bounded(stdout: &mut impl std::io::Read, dst: &Path, limit: u64) -> Result<(), SandboxError> {
    use std::io::Write;
    let mut file = fs::File::create(dst).map_err(|e| SandboxError::Io(format!("create {}: {e}", dst.display())))?;
    let mut total = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = stdout.read(&mut buf).map_err(|e| SandboxError::Io(format!("read archive stream: {e}")))?;
        if n == 0 {
            return Ok(());
        }
        total = total.saturating_add(n as u64);
        if total > limit {
            return Err(SandboxError::Config("packaged project archive exceeds 2 GiB limit".into()));
        }
        file.write_all(&buf[..n]).map_err(|e| SandboxError::Io(format!("write {}: {e}", dst.display())))?;
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn bounded_stream_terminates_subprocesses_holding_stdout_and_stderr() {
        let dst = std::env::temp_dir().join(format!("yori-stream-test-{}.bin", std::process::id()));
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "(sleep 30) & yes 0123456789abcdef"]);
        let start = std::time::Instant::now();
        let err = stream_command_bounded(&mut cmd, None, &dst, 1024).expect_err("must reject oversized stream");
        assert!(matches!(err, SandboxError::Config(_)), "unexpected error: {err}");
        assert!(start.elapsed() < Duration::from_secs(5), "hung waiting for child stderr");
        assert!(!dst.exists(), "partial output must be removed");
    }
}
