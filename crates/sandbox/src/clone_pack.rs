//! Verified host project folder packaging (`git bundle` or `.tar.gz`) with
//! TOCTOU directory-fd pinning, inherited-Git-env isolation, streaming size
//! bounds, timeout, and cancellation enforcement.

#[cfg(all(test, unix))]
use crate::clone_git::INHERITED_GIT_ENV;
use crate::clone_git::{
    CLONE_STAGING_MARKER, CLONE_STAGING_MARKER_CONTENT, IsolatedGitDir, configure_isolated_git_cmd,
};
use crate::clone_stream::{
    StreamBounds, scan_command_stdout_bounded, scan_for_hidden_index_flags, stream_command_bounded,
};
use crate::provider::SandboxError;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

static CLONE_SEQ: AtomicU64 = AtomicU64::new(0);
const CLONE_STAGING_LOCK: &str = ".yori-clone.lock";
const CLONE_STAGING_LOCK_TIMEOUT: Duration = Duration::from_secs(15);

/// Hard upper bound on cloned project archives (2 GiB).
pub const MAX_CLONE_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Acquire an exclusive advisory lock on `staging_dir/.yori-clone.lock` and
/// sweep any abandoned staging archives or temp git dirs from crashed clones.
pub(crate) fn lock_and_sweep_clone_staging(
    staging_dir: &Path,
    cancelled: &AtomicBool,
) -> Result<fs::File, SandboxError> {
    ensure_real_staging_dir(staging_dir, true)?;
    let lock = open_clone_staging_lock(staging_dir, cancelled, false)?;
    sweep_clone_staging_entries(staging_dir);
    Ok(lock)
}

/// Best-effort non-blocking cleanup of abandoned clone staging artifacts on VM startup.
pub(crate) fn try_sweep_abandoned_clone_staging(staging_dir: &Path) {
    if !matches!(ensure_real_staging_dir(staging_dir, false), Ok(true)) {
        return;
    }
    let never = AtomicBool::new(false);
    if let Ok(_lock) = open_clone_staging_lock(staging_dir, &never, true) {
        sweep_clone_staging_entries(staging_dir);
    }
}

fn ensure_real_staging_dir(staging_dir: &Path, create: bool) -> Result<bool, SandboxError> {
    match fs::symlink_metadata(staging_dir) {
        Ok(meta) if meta.file_type().is_dir() => Ok(true),
        Ok(_) => Err(SandboxError::Config(format!(
            "refusing to use symlinked or non-directory clone staging path {}",
            staging_dir.display()
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => create_verified_staging_dir(staging_dir, create),
        Err(e) => Err(SandboxError::Io(format!("inspect {}: {e}", staging_dir.display()))),
    }
}

fn create_verified_staging_dir(staging_dir: &Path, create: bool) -> Result<bool, SandboxError> {
    if !create {
        return Ok(false);
    }
    crate::image::create_private_dir(staging_dir)?;
    let meta = fs::symlink_metadata(staging_dir)
        .map_err(|err| SandboxError::Io(format!("inspect {}: {err}", staging_dir.display())))?;
    if !meta.file_type().is_dir() {
        return Err(SandboxError::Config(format!(
            "clone staging path {} is not a real directory",
            staging_dir.display()
        )));
    }
    Ok(true)
}

fn open_clone_staging_lock(
    staging_dir: &Path,
    cancelled: &AtomicBool,
    non_blocking: bool,
) -> Result<fs::File, SandboxError> {
    let lock_path = staging_dir.join(CLONE_STAGING_LOCK);
    let mut opts = fs::OpenOptions::new();
    opts.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts.open(&lock_path).map_err(|e| SandboxError::Io(format!("open {}: {e}", lock_path.display())))?;
    #[cfg(unix)]
    flock_clone_staging(&file, &lock_path, cancelled, non_blocking)?;
    #[cfg(not(unix))]
    let _ = (cancelled, non_blocking);
    Ok(file)
}

#[cfg(unix)]
fn flock_clone_staging(
    file: &fs::File,
    lock_path: &Path,
    cancelled: &AtomicBool,
    non_blocking: bool,
) -> Result<(), SandboxError> {
    use std::os::unix::io::AsRawFd;
    let deadline = Instant::now() + if non_blocking { Duration::from_millis(30) } else { CLONE_STAGING_LOCK_TIMEOUT };
    loop {
        if cancelled.load(Ordering::SeqCst) {
            return Err(SandboxError::HelperFailed("sandbox clone cancelled because daemon is stopping".into()));
        }
        // SAFETY: `file` is an open descriptor and `LOCK_EX | LOCK_NB` is a standard flock flag.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::WouldBlock && err.raw_os_error() != Some(libc::EINTR) {
            return Err(SandboxError::Io(format!("lock {}: {err}", lock_path.display())));
        }
        if Instant::now() >= deadline {
            let msg = if non_blocking {
                "clone staging is currently in use"
            } else {
                "timed out waiting for another sandbox clone to finish"
            };
            return Err(SandboxError::HelperFailed(msg.into()));
        }
        std::thread::sleep(Duration::from_millis(if non_blocking { 10 } else { 50 }));
    }
}

fn sweep_clone_staging_entries(staging_dir: &Path) {
    let Ok(entries) = fs::read_dir(staging_dir) else { return };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        let fname = entry.file_name();
        let Some(name) = fname.to_str() else { continue };
        let path = entry.path();
        if ft.is_file() && is_owned_staging_file(name) {
            let _ = fs::remove_file(&path);
        } else if ft.is_dir() && is_owned_staging_git_dir(&path, name) {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

fn is_clone_stamp(stamp: &str) -> bool {
    let Some((pid, seq)) = stamp.split_once('-') else { return false };
    !pid.is_empty()
        && !seq.is_empty()
        && pid.bytes().all(|b| b.is_ascii_digit())
        && seq.bytes().all(|b| b.is_ascii_digit())
}

fn is_owned_staging_file(name: &str) -> bool {
    if let Some(rest) = name.strip_prefix(".yori-clone-") {
        return rest.strip_suffix(".bundle").or_else(|| rest.strip_suffix(".tar.gz")).is_some_and(is_clone_stamp);
    }
    name.strip_prefix(".git-status-").is_some_and(is_clone_stamp)
}

fn is_owned_staging_git_dir(path: &Path, name: &str) -> bool {
    if !name.strip_prefix(".git-safe-").is_some_and(is_clone_stamp) {
        return false;
    }
    let marker = path.join(CLONE_STAGING_MARKER);
    fs::symlink_metadata(&marker).is_ok_and(|m| m.file_type().is_file())
        && fs::read(&marker).is_ok_and(|bytes| bytes == CLONE_STAGING_MARKER_CONTENT)
}

/// Open the validated canonical project folder without following symlinks
/// (`O_DIRECTORY | O_NOFOLLOW` on Unix), verifying that the opened descriptor
/// still resolves to `canonical` to prevent TOCTOU symlink swaps before export.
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
pub(crate) fn fd_real_path(file: &fs::File) -> Result<PathBuf, SandboxError> {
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum GitLayout {
    None,
    Directory,
    UnsupportedFileOrLink,
}

#[cfg(unix)]
fn detect_git_layout(dir: &fs::File) -> Result<GitLayout, SandboxError> {
    use std::os::unix::io::AsRawFd;
    let name = c".git";
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `dir` is a valid directory fd and `name` is a static NUL-terminated C string.
    if unsafe { libc::fstatat(dir.as_raw_fd(), name.as_ptr(), stat.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ENOENT) {
            return Ok(GitLayout::None);
        }
        return Err(SandboxError::Io(format!("inspect .git in clone source: {err}")));
    }
    // SAFETY: `fstatat` succeeded and initialized `stat`.
    if (unsafe { stat.assume_init() }.st_mode & libc::S_IFMT) == libc::S_IFDIR {
        Ok(GitLayout::Directory)
    } else {
        Ok(GitLayout::UnsupportedFileOrLink)
    }
}

/// Packaged host project artifact ready to stream into the sandbox guest.
#[derive(Debug)]
pub(crate) struct PackagedProject {
    pub path: PathBuf,
    pub is_git: bool,
    pub git_head_ref: Option<String>,
}

/// Package a verified host project directory handle into either a `git bundle`
/// or a `.tar.gz` archive, enforcing [`MAX_CLONE_ARCHIVE_BYTES`], `timeout`,
/// and `cancelled` incrementally while streaming child stdout.
pub(crate) fn package_host_project(
    source_dir: &fs::File,
    host_folder: &Path,
    staging_dir: &Path,
    _project_name: &str,
    timeout: Duration,
    cancelled: &Arc<AtomicBool>,
) -> Result<PackagedProject, SandboxError> {
    let seq = CLONE_SEQ.fetch_add(1, Ordering::Relaxed);
    let stamp = format!("{}-{seq}", std::process::id());
    #[cfg(unix)]
    let git_layout = detect_git_layout(source_dir)?;
    #[cfg(not(unix))]
    let git_layout = match fs::symlink_metadata(host_folder.join(".git")) {
        Ok(m) if m.is_dir() => GitLayout::Directory,
        Ok(_) => GitLayout::UnsupportedFileOrLink,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => GitLayout::None,
        Err(e) => return Err(SandboxError::Io(format!("inspect .git in clone source: {e}"))),
    };
    if git_layout == GitLayout::UnsupportedFileOrLink {
        return Err(SandboxError::Config(
            "cloning a linked Git worktree, submodule, or symlinked .git into sandbox is not supported; clone the main repository or mount the folder instead".into(),
        ));
    }
    let deadline = Instant::now() + timeout;
    if git_layout == GitLayout::Directory {
        let isolated = IsolatedGitDir::prepare(source_dir, staging_dir, &stamp)?;
        reject_gitlinks(source_dir, host_folder, &isolated, deadline, cancelled)?;
        reject_dirty_git_worktree(source_dir, host_folder, &isolated, deadline, cancelled)?;
        isolated.verify_unchanged(source_dir)?;
        let bundle = staging_dir.join(format!(".yori-clone-{stamp}.bundle"));
        let mut cmd = Command::new("git");
        // Run strictly against the sanitized synthetic GIT_DIR and export only HEAD, local branches, and tags.
        configure_isolated_git_cmd(&mut cmd, isolated.path());
        cmd.args(["bundle", "create", "-", "HEAD", "--glob=refs/heads/*", "--glob=refs/tags/*"]);
        let bounds = StreamBounds::for_deadline(MAX_CLONE_ARCHIVE_BYTES, deadline, cancelled.clone())?;
        stream_command_bounded(&mut cmd, Some(source_dir), &bundle, bounds).map_err(|e| match e {
            SandboxError::Config(_) | SandboxError::HelperFailed(_) => e,
            other => SandboxError::Io(format!(
                "git bundle failed for '{}' (make at least one commit before cloning into sandbox): {other}",
                host_folder.display()
            )),
        })?;
        if let Err(err) = isolated.verify_unchanged(source_dir) {
            let _ = fs::remove_file(&bundle);
            return Err(err);
        }
        return Ok(PackagedProject { path: bundle, is_git: true, git_head_ref: Some(isolated.head_ref().to_string()) });
    }
    let archive = staging_dir.join(format!(".yori-clone-{stamp}.tar.gz"));
    let mut cmd = Command::new("tar");
    cmd.env("COPYFILE_DISABLE", "1").args(["-czf", "-", "."]);
    let bounds = StreamBounds::for_deadline(MAX_CLONE_ARCHIVE_BYTES, deadline, cancelled.clone())?;
    stream_command_bounded(&mut cmd, Some(source_dir), &archive, bounds)?;
    Ok(PackagedProject { path: archive, is_git: false, git_head_ref: None })
}
fn reject_gitlinks(
    source_dir: &fs::File,
    host_folder: &Path,
    isolated: &IsolatedGitDir,
    deadline: Instant,
    cancelled: &Arc<AtomicBool>,
) -> Result<(), SandboxError> {
    type GitScanFn = fn(&mut std::process::ChildStdout, &Path) -> Result<(), SandboxError>;
    let checks: &[(&[&str], GitScanFn)] = &[
        (&["ls-tree", "-r", "-z", "HEAD"], scan_for_gitlink_mode),
        (&["ls-files", "--stage", "-z"], scan_for_gitlink_mode),
        (&["ls-files", "-v", "-z"], scan_for_hidden_index_flags),
        (&["for-each-ref", "--count=1", "refs/replace"], scan_for_replace_refs),
    ];
    for &(args, scanner) in checks {
        let mut cmd = Command::new("git");
        configure_isolated_git_cmd(&mut cmd, isolated.path());
        cmd.args(args);
        let bounds = StreamBounds::for_deadline(0, deadline, cancelled.clone())?;
        scan_command_stdout_bounded(&mut cmd, Some(source_dir), bounds, |stdout, _| scanner(stdout, host_folder))?;
    }
    Ok(())
}
fn scan_for_gitlink_mode(stdout: &mut std::process::ChildStdout, host_folder: &Path) -> Result<(), SandboxError> {
    let mut reader = BufReader::new(stdout);
    let mut entry = Vec::new();
    while reader.read_until(0, &mut entry).map_err(|e| SandboxError::Io(format!("read git tree: {e}")))? > 0 {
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
fn scan_for_replace_refs(stdout: &mut std::process::ChildStdout, host_folder: &Path) -> Result<(), SandboxError> {
    let mut byte = [0u8; 1];
    if stdout.read(&mut byte).map_err(|e| SandboxError::Io(format!("read git replace refs: {e}")))? > 0 {
        return Err(SandboxError::Config(format!(
            "repository '{}' uses Git replacement refs (refs/replace) that git bundle cannot clone safely; mount the folder instead",
            host_folder.display()
        )));
    }
    Ok(())
}

fn reject_dirty_git_worktree(
    source_dir: &fs::File,
    host_folder: &Path,
    isolated: &IsolatedGitDir,
    deadline: Instant,
    cancelled: &Arc<AtomicBool>,
) -> Result<(), SandboxError> {
    let status_out = isolated.status_probe_path();
    let mut cmd = Command::new("git");
    configure_isolated_git_cmd(&mut cmd, isolated.path());
    cmd.args(["--work-tree=.", "status", "--porcelain", "--untracked-files=normal", "--ignore-submodules=all"]);
    let bounds = StreamBounds::for_deadline(64 * 1024, deadline, cancelled.clone())?;
    let run = stream_command_bounded(&mut cmd, Some(source_dir), status_out, bounds);
    let dirty = match run {
        Ok(()) => fs::metadata(status_out).map_or(true, |m| m.len() > 0),
        Err(SandboxError::Config(_)) => true,
        Err(err) => {
            let _ = fs::remove_file(status_out);
            return Err(err);
        }
    };
    let _ = fs::remove_file(status_out);
    if dirty {
        return Err(SandboxError::Config(format!(
            "repository '{}' has uncommitted or untracked changes that git bundle would omit; commit or stash them first (or mount the folder read-write instead)",
            host_folder.display()
        )));
    }
    Ok(())
}

#[cfg(all(test, unix))]
#[path = "macos_helper_tests.rs"]
mod tests;
