//! Bounded subprocess streaming with timeout, cancellation, and directory-fd pinning.

use crate::provider::SandboxError;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub(crate) struct StreamBounds {
    pub limit: u64,
    pub timeout: Duration,
    pub cancelled: Arc<AtomicBool>,
}

impl StreamBounds {
    pub(crate) fn for_deadline(
        limit: u64,
        deadline: Instant,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Self, SandboxError> {
        let timeout = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| SandboxError::HelperFailed("project packaging timed out before completion".into()))?;
        Ok(Self { limit, timeout, cancelled })
    }
}

pub(crate) fn stream_command_bounded(
    cmd: &mut Command,
    work_dir: Option<&fs::File>,
    dst: &Path,
    bounds: StreamBounds,
) -> Result<(), SandboxError> {
    let res = run_command_with_stdout(cmd, work_dir, bounds, |stdout, limit| copy_stream_bounded(stdout, dst, limit));
    if res.is_err() {
        let _ = fs::remove_file(dst);
    }
    res
}

pub(crate) fn scan_command_stdout_bounded<T>(
    cmd: &mut Command,
    work_dir: Option<&fs::File>,
    bounds: StreamBounds,
    scan: impl FnOnce(&mut std::process::ChildStdout, u64) -> Result<T, SandboxError>,
) -> Result<T, SandboxError> {
    run_command_with_stdout(cmd, work_dir, bounds, scan)
}

fn run_command_with_stdout<T>(
    cmd: &mut Command,
    work_dir: Option<&fs::File>,
    bounds: StreamBounds,
    consume: impl FnOnce(&mut std::process::ChildStdout, u64) -> Result<T, SandboxError>,
) -> Result<T, SandboxError> {
    if bounds.cancelled.load(Ordering::SeqCst) {
        return Err(SandboxError::HelperFailed("sandbox clone cancelled because daemon is stopping".into()));
    }
    configure_child_process(cmd, work_dir);
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| SandboxError::Io(format!("spawn archive helper: {e}")))?;
    let mut stdout = child.stdout.take().ok_or_else(|| SandboxError::Io("missing archive stdout".into()))?;
    let stderr_rx = child.stderr.take().map(spawn_bounded_stderr_reader);
    let watchdog = spawn_process_watchdog(child.id(), bounds.timeout, bounds.cancelled);

    let read_res = consume(&mut stdout, bounds.limit);
    drop(stdout);
    let (status_res, detail, abort_reason) = finish_child_process(&mut child, read_res.is_err(), stderr_rx, watchdog);
    if let Some(reason) = abort_reason {
        return Err(SandboxError::HelperFailed(reason));
    }
    let value = read_res?;
    let status = status_res.map_err(|e| SandboxError::Io(format!("wait archive helper: {e}")))?;
    if !status.success() {
        return Err(SandboxError::Io(if detail.is_empty() { "archive command failed".into() } else { detail }));
    }
    Ok(value)
}

fn finish_child_process(
    child: &mut std::process::Child,
    read_failed: bool,
    stderr_rx: Option<std::sync::mpsc::Receiver<String>>,
    watchdog: ProcessWatchdog,
) -> (std::io::Result<std::process::ExitStatus>, String, Option<String>) {
    let pid = child.id();
    if read_failed {
        kill_process_tree(child);
    }
    // Keep the process-group leader unreaped until stderr drains so `-pgid`
    // remains owned and cannot be reused while signaling lingering descendants.
    let (detail, stderr_abort) = wait_stderr_bounded(stderr_rx, pid, watchdog.deadline, &watchdog.cancelled);
    let status_res = reap_child_synced(child, &watchdog.reaped);
    let _ = watchdog.handle.join();
    let abort_reason = watchdog.aborted.lock().unwrap().take().or(stderr_abort);
    (status_res, detail, abort_reason)
}

fn reap_child_synced(
    child: &mut std::process::Child,
    reaped: &Mutex<bool>,
) -> std::io::Result<std::process::ExitStatus> {
    loop {
        {
            let mut done = reaped.lock().unwrap();
            if let Some(status) = child.try_wait()? {
                *done = true;
                return Ok(status);
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn configure_child_process(cmd: &mut Command, work_dir: Option<&fs::File>) {
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        use std::os::unix::process::CommandExt;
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
}

struct ProcessWatchdog {
    reaped: Arc<Mutex<bool>>,
    aborted: Arc<Mutex<Option<String>>>,
    deadline: Instant,
    cancelled: Arc<AtomicBool>,
    handle: thread::JoinHandle<()>,
}

fn spawn_process_watchdog(pid: u32, timeout: Duration, cancelled: Arc<AtomicBool>) -> ProcessWatchdog {
    let reaped = Arc::new(Mutex::new(false));
    let aborted = Arc::new(Mutex::new(None));
    let (reaped_w, aborted_w, cancelled_w) = (reaped.clone(), aborted.clone(), cancelled.clone());
    let deadline = Instant::now() + timeout;
    let handle = thread::spawn(move || {
        loop {
            {
                let done = reaped_w.lock().unwrap();
                if *done {
                    break;
                }
                if cancelled_w.load(Ordering::SeqCst) {
                    *aborted_w.lock().unwrap() = Some("sandbox clone cancelled because daemon is stopping".into());
                    kill_pid_tree(pid);
                    break;
                }
                if Instant::now() >= deadline {
                    *aborted_w.lock().unwrap() = Some("packaging project archive timed out".into());
                    kill_pid_tree(pid);
                    break;
                }
            }
            thread::sleep(Duration::from_millis(50));
        }
    });
    ProcessWatchdog { reaped, aborted, deadline, cancelled, handle }
}

fn kill_pid_tree(pid: u32) {
    #[cfg(unix)]
    {
        let pgid = pid as libc::pid_t;
        if pgid > 0 {
            // SAFETY: child was spawned with `process_group(0)` so `-pgid` targets only its tree.
            unsafe { libc::kill(-pgid, libc::SIGKILL) };
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
}

fn kill_process_tree(child: &mut std::process::Child) {
    kill_pid_tree(child.id());
    let _ = child.kill();
}

fn spawn_bounded_stderr_reader(stderr: std::process::ChildStderr) -> std::sync::mpsc::Receiver<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = thread::spawn(move || {
        let _ = tx.send(drain_bounded_stderr(stderr, 8192));
    });
    rx
}

fn wait_stderr_bounded(
    rx: Option<std::sync::mpsc::Receiver<String>>,
    pid: u32,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> (String, Option<String>) {
    let Some(rx) = rx else { return (String::new(), None) };
    loop {
        match rx.recv_timeout(Duration::from_millis(25)) {
            Ok(detail) => return (detail, None),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return (String::new(), None),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if cancelled.load(Ordering::SeqCst) {
                    kill_pid_tree(pid);
                    return (
                        rx.recv_timeout(Duration::from_millis(200)).unwrap_or_default(),
                        Some("sandbox clone cancelled because daemon is stopping".into()),
                    );
                }
                if Instant::now() >= deadline {
                    kill_pid_tree(pid);
                    return (
                        rx.recv_timeout(Duration::from_millis(200)).unwrap_or_default(),
                        Some("packaging project archive timed out".into()),
                    );
                }
            }
        }
    }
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
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut file = opts.open(dst).map_err(|e| SandboxError::Io(format!("create {}: {e}", dst.display())))?;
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

/// Scan `git ls-files -v -z` output for `assume-unchanged` (lowercase tag) or
/// `skip-worktree` (`S`) entries that hide local tracked edits from `git status`.
pub(crate) fn scan_for_hidden_index_flags(
    stdout: &mut std::process::ChildStdout,
    host_folder: &Path,
) -> Result<(), SandboxError> {
    use std::io::{BufRead, BufReader};
    let mut reader = BufReader::new(stdout);
    let mut entry = Vec::new();
    loop {
        entry.clear();
        let n = reader.read_until(0, &mut entry).map_err(|e| SandboxError::Io(format!("read git index: {e}")))?;
        if n == 0 {
            return Ok(());
        }
        if let Some(&tag) = entry.first()
            && (tag.is_ascii_lowercase() || tag == b'S')
        {
            return Err(SandboxError::Config(format!(
                "repository '{}' has index entries marked assume-unchanged or skip-worktree that hide local edits from git bundle; clear those flags first (or mount the folder read-write instead)",
                host_folder.display()
            )));
        }
    }
}

pub(crate) fn scan_for_gitlink_mode(
    stdout: &mut std::process::ChildStdout,
    host_folder: &Path,
) -> Result<(), SandboxError> {
    let mut reader = std::io::BufReader::new(stdout);
    let mut entry = Vec::new();
    while std::io::BufRead::read_until(&mut reader, 0, &mut entry)
        .map_err(|e| SandboxError::Io(format!("read git tree: {e}")))?
        > 0
    {
        if entry.starts_with(b"160000 ") {
            return Err(SandboxError::Config(format!(
                "repository '{}' contains an embedded Git repository (gitlink) that git bundle cannot clone; mount the folder instead",
                host_folder.display()
            )));
        }
        entry.clear();
    }
    Ok(())
}

pub(crate) fn scan_for_replace_refs(
    stdout: &mut std::process::ChildStdout,
    host_folder: &Path,
) -> Result<(), SandboxError> {
    if std::io::Read::read(stdout, &mut [0u8; 1])
        .map_err(|e| SandboxError::Io(format!("read git replace refs: {e}")))?
        > 0
    {
        return Err(SandboxError::Config(format!(
            "repository '{}' uses Git replacement refs (refs/replace) that git bundle cannot clone safely; mount the folder instead",
            host_folder.display()
        )));
    }
    Ok(())
}

/// Resolve `HEAD^{commit}` against the isolated `GIT_DIR` and validate its hex OID.
pub(crate) fn resolve_head_oid(
    source_dir: &fs::File,
    git_dir: &Path,
    bounds: StreamBounds,
) -> Result<String, SandboxError> {
    let mut cmd = Command::new("git");
    crate::clone_git::configure_isolated_git_cmd(&mut cmd, git_dir);
    cmd.args(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]);
    let mut raw = Vec::new();
    scan_command_stdout_bounded(&mut cmd, Some(source_dir), bounds, |stdout, _| {
        use std::io::Read;
        stdout.take(128).read_to_end(&mut raw).map_err(|e| SandboxError::Io(format!("read git HEAD oid: {e}")))?;
        Ok(())
    })?;
    let oid = String::from_utf8_lossy(&raw).trim().to_ascii_lowercase();
    if matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(oid)
    } else {
        Err(SandboxError::Config("repository has no valid HEAD commit to clone".into()))
    }
}
