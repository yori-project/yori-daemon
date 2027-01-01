//! Verified host project folder packaging (`git bundle` or `.tar.gz`) with
//! TOCTOU directory-fd pinning, inherited-Git-env isolation, streaming size
//! bounds, timeout, and cancellation enforcement.

use crate::clone_stream::{StreamBounds, stream_command_bounded};
use crate::provider::SandboxError;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

static CLONE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Hard upper bound on cloned project archives (2 GiB).
pub const MAX_CLONE_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

const INHERITED_GIT_ENV: [&str; 11] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_PREFIX",
    "GIT_SUPER_PREFIX",
    "GIT_CEILING_DIRECTORIES",
];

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
    project_name: &str,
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
    let opts = StreamBounds { limit: MAX_CLONE_ARCHIVE_BYTES, timeout, cancelled: cancelled.clone() };
    if git_layout == GitLayout::Directory {
        reject_dirty_git_worktree(source_dir, host_folder, staging_dir, &stamp, &opts)?;
        let git_head_ref = detect_git_head_ref(source_dir, staging_dir, &stamp, &opts)?;
        let bundle = staging_dir.join(format!("{project_name}-{stamp}.bundle"));
        let mut cmd = Command::new("git");
        // Explicitly bind `--git-dir=.git` inside the pinned directory so Git
        // never walks upward into a parent repository when `.git` is empty/invalid.
        // Export only HEAD, local branches, and tags so `refs/stash` is never leaked.
        cmd.args([
            "--git-dir=.git",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
            "bundle",
            "create",
            "-",
            "HEAD",
            "--branches",
            "--tags",
        ]);
        cmd.env("GIT_OPTIONAL_LOCKS", "0").env("GIT_TERMINAL_PROMPT", "0");
        for var in INHERITED_GIT_ENV {
            cmd.env_remove(var);
        }
        stream_command_bounded(&mut cmd, Some(source_dir), &bundle, opts).map_err(|e| match e {
            SandboxError::Config(_) | SandboxError::HelperFailed(_) => e,
            other => SandboxError::Io(format!(
                "git bundle failed for '{}' (make at least one commit before cloning into sandbox): {other}",
                host_folder.display()
            )),
        })?;
        return Ok(PackagedProject { path: bundle, is_git: true, git_head_ref: Some(git_head_ref) });
    }

    let archive = staging_dir.join(format!("{project_name}-{stamp}.tar.gz"));
    let mut cmd = Command::new("tar");
    cmd.args(["-czf", "-", "."]);
    stream_command_bounded(&mut cmd, Some(source_dir), &archive, opts)?;
    Ok(PackagedProject { path: archive, is_git: false, git_head_ref: None })
}

fn reject_dirty_git_worktree(
    source_dir: &fs::File,
    host_folder: &Path,
    staging_dir: &Path,
    stamp: &str,
    opts: &StreamBounds,
) -> Result<(), SandboxError> {
    let status_out = staging_dir.join(format!(".git-status-{stamp}"));
    let mut cmd = Command::new("git");
    cmd.args([
        "--git-dir=.git",
        "--work-tree=.",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=/dev/null",
        "status",
        "--porcelain",
        "--untracked-files=normal",
    ]);
    cmd.env("GIT_OPTIONAL_LOCKS", "0").env("GIT_TERMINAL_PROMPT", "0");
    for var in INHERITED_GIT_ENV {
        cmd.env_remove(var);
    }
    let bounds = StreamBounds { limit: 64 * 1024, timeout: opts.timeout, cancelled: opts.cancelled.clone() };
    let run = stream_command_bounded(&mut cmd, Some(source_dir), &status_out, bounds);
    let dirty = match run {
        Ok(()) => fs::metadata(&status_out).map_or(true, |m| m.len() > 0),
        Err(SandboxError::Config(_)) => true,
        Err(err) => {
            let _ = fs::remove_file(&status_out);
            return Err(err);
        }
    };
    let _ = fs::remove_file(&status_out);
    if dirty {
        return Err(SandboxError::Config(format!(
            "repository '{}' has uncommitted or untracked changes that git bundle would omit; commit or stash them first (or mount the folder read-write instead)",
            host_folder.display()
        )));
    }
    Ok(())
}

fn detect_git_head_ref(
    source_dir: &fs::File,
    staging_dir: &Path,
    stamp: &str,
    opts: &StreamBounds,
) -> Result<String, SandboxError> {
    let ref_out = staging_dir.join(format!(".git-head-{stamp}"));
    let mut cmd = Command::new("git");
    cmd.args([
        "--git-dir=.git",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=/dev/null",
        "symbolic-ref",
        "-q",
        "HEAD",
    ]);
    cmd.env("GIT_OPTIONAL_LOCKS", "0").env("GIT_TERMINAL_PROMPT", "0");
    for var in INHERITED_GIT_ENV {
        cmd.env_remove(var);
    }
    let bounds = StreamBounds { limit: 4096, timeout: opts.timeout, cancelled: opts.cancelled.clone() };
    let symref = match stream_command_bounded(&mut cmd, Some(source_dir), &ref_out, bounds) {
        Ok(()) => fs::read_to_string(&ref_out).ok().map(|s| s.trim().to_string()).unwrap_or_default(),
        Err(SandboxError::HelperFailed(why)) => {
            let _ = fs::remove_file(&ref_out);
            return Err(SandboxError::HelperFailed(why));
        }
        Err(_) => String::new(),
    };
    let _ = fs::remove_file(&ref_out);
    Ok(if symref.starts_with("refs/heads/") { symref } else { String::new() })
}

#[cfg(all(test, unix))]
#[path = "macos_helper_tests.rs"]
mod tests;
