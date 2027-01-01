//! Safe isolated `GIT_DIR` construction for host-side project cloning.
//!
//! Builds a temporary private Git metadata directory with a clean, hardcoded
//! config so host `git status` and `git bundle` never read an untrusted
//! repository's `.git/config` (blocking `filter.*.clean`, `filter.*.process`,
//! `core.fsmonitor`, `core.sshCommand`, `diff.*.textconv`, and `include.*`).

use crate::clone_pack::fd_real_path;
use crate::provider::SandboxError;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

const MAX_CONFIG_BYTES: usize = 256 * 1024;
const MAX_HEAD_BYTES: usize = 4096;

pub(crate) const INHERITED_GIT_ENV: [&str; 15] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_SYSTEM",
    "GIT_PREFIX",
    "GIT_SUPER_PREFIX",
    "GIT_CEILING_DIRECTORIES",
    "GIT_EXTERNAL_DIFF",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum GitObjectFormat {
    Sha1,
    Sha256,
}

/// Temporary synthetic `GIT_DIR` pointing at verified non-symlink repo data
/// with a sanitized config; automatically removed on drop.
pub(crate) struct IsolatedGitDir {
    dir: PathBuf,
    status_probe: PathBuf,
    head_ref: String,
}

impl IsolatedGitDir {
    pub(crate) fn path(&self) -> &Path {
        &self.dir
    }

    pub(crate) fn status_probe_path(&self) -> &Path {
        &self.status_probe
    }

    pub(crate) fn head_ref(&self) -> &str {
        &self.head_ref
    }

    #[cfg(unix)]
    pub(crate) fn prepare(source_dir: &File, staging_dir: &Path, stamp: &str) -> Result<Self, SandboxError> {
        let (git_fd, real_git, format, head_bytes) = validate_source_git_dir(source_dir)?;
        let dir = create_private_git_dir(staging_dir, stamp)?;
        let status_probe = staging_dir.join(format!(".git-status-{stamp}"));
        let guard = Self { dir, status_probe, head_ref: parse_head_branch_ref(&head_bytes) };
        populate_synthetic_git_dir(&guard.dir, &git_fd, &real_git, format, &head_bytes)?;
        Ok(guard)
    }

    #[cfg(not(unix))]
    pub(crate) fn prepare(_source_dir: &File, staging_dir: &Path, stamp: &str) -> Result<Self, SandboxError> {
        let _ = (staging_dir, stamp);
        Err(SandboxError::UnsupportedPlatform("isolated git cloning requires Unix".into()))
    }
}

#[cfg(unix)]
fn validate_source_git_dir(source_dir: &File) -> Result<(File, PathBuf, GitObjectFormat, Vec<u8>), SandboxError> {
    ensure_entry_absent(
        source_dir,
        c".gitmodules",
        "cloning a Git repository with submodules into sandbox is not supported; mount the folder instead",
    )?;
    let git_fd = open_dir_nofollow(source_dir, c".git", ".git")?;
    let real_source = fd_real_path(source_dir)?;
    let real_git = fd_real_path(&git_fd)?;
    if real_git != real_source.join(".git") {
        return Err(SandboxError::Config("repository .git changed during validation; refusing to clone".into()));
    }
    let format = parse_safe_git_format(&read_regular_nofollow(&git_fd, c"config", MAX_CONFIG_BYTES, ".git/config")?)?;
    let head_bytes = read_regular_nofollow(&git_fd, c"HEAD", MAX_HEAD_BYTES, ".git/HEAD")?;
    verify_git_dirs(&git_fd)?;
    Ok((git_fd, real_git, format, head_bytes))
}

impl Drop for IsolatedGitDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Configure `cmd` to run `git` strictly against `git_dir` with system, global,
/// and inherited configuration disabled.
pub(crate) fn configure_isolated_git_cmd(cmd: &mut Command, git_dir: &Path) {
    cmd.arg(format!("--git-dir={}", git_dir.display()));
    cmd.env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ATTR_NOSYSTEM", "1");
    for var in INHERITED_GIT_ENV {
        cmd.env_remove(var);
    }
}

#[cfg(unix)]
fn populate_synthetic_git_dir(
    dst: &Path,
    git_fd: &File,
    real_git: &Path,
    format: GitObjectFormat,
    head_bytes: &[u8],
) -> Result<(), SandboxError> {
    let config = match format {
        GitObjectFormat::Sha1 => {
            "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = false\n\tfsmonitor = false\n\thooksPath = /dev/null\n"
        }
        GitObjectFormat::Sha256 => {
            "[core]\n\trepositoryformatversion = 1\n\tfilemode = true\n\tbare = false\n\tfsmonitor = false\n\thooksPath = /dev/null\n[extensions]\n\tobjectformat = sha256\n"
        }
    };
    fs::write(dst.join("config"), config).map_err(|e| SandboxError::Io(format!("write isolated git config: {e}")))?;
    fs::write(dst.join("HEAD"), head_bytes).map_err(|e| SandboxError::Io(format!("write isolated git HEAD: {e}")))?;
    for dir_name in ["objects", "refs"] {
        std::os::unix::fs::symlink(real_git.join(dir_name), dst.join(dir_name))
            .map_err(|e| SandboxError::Io(format!("link isolated git {dir_name}: {e}")))?;
    }
    for (cname, name) in [(c"packed-refs", "packed-refs"), (c"index", "index"), (c"shallow", "shallow")] {
        if optional_entry_is_regular(git_fd, cname, name)? {
            std::os::unix::fs::symlink(real_git.join(name), dst.join(name))
                .map_err(|e| SandboxError::Io(format!("link isolated git {name}: {e}")))?;
        }
    }
    copy_optional_exclude(dst, git_fd)
}

#[cfg(unix)]
fn copy_optional_exclude(dst: &Path, git_fd: &File) -> Result<(), SandboxError> {
    let Some(info_fd) = open_optional_dir_nofollow(git_fd, c"info", ".git/info")? else {
        return Ok(());
    };
    if !optional_entry_is_regular(&info_fd, c"exclude", ".git/info/exclude")? {
        return Ok(());
    }
    let bytes = read_regular_nofollow(&info_fd, c"exclude", MAX_CONFIG_BYTES, ".git/info/exclude")?;
    let info_dst = dst.join("info");
    fs::create_dir_all(&info_dst).map_err(|e| SandboxError::Io(format!("create isolated git info dir: {e}")))?;
    fs::write(info_dst.join("exclude"), bytes).map_err(|e| SandboxError::Io(format!("write isolated git exclude: {e}")))
}

#[cfg(unix)]
fn verify_git_dirs(git_fd: &File) -> Result<(), SandboxError> {
    ensure_entry_absent(
        git_fd,
        c"modules",
        "cloning a Git repository with submodules into sandbox is not supported; mount the folder instead",
    )?;
    let objects_fd = open_dir_nofollow(git_fd, c"objects", ".git/objects")?;
    let _refs_fd = open_dir_nofollow(git_fd, c"refs", ".git/refs")?;
    if let Some(info_fd) = open_optional_dir_nofollow(&objects_fd, c"info", ".git/objects/info")? {
        ensure_entry_absent(
            &info_fd,
            c"alternates",
            "cloning a Git repository with object alternates into sandbox is not supported; mount the folder instead",
        )?;
    }
    Ok(())
}

#[cfg(unix)]
fn ensure_entry_absent(parent: &File, name: &std::ffi::CStr, message: &str) -> Result<(), SandboxError> {
    use std::os::unix::io::AsRawFd;
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `parent` is a valid directory fd and `name` is NUL-terminated.
    let rc = unsafe { libc::fstatat(parent.as_raw_fd(), name.as_ptr(), st.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
    if rc == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOENT) {
        return Err(SandboxError::Config(message.into()));
    }
    Ok(())
}

#[cfg(unix)]
fn open_optional_dir_nofollow(parent: &File, name: &std::ffi::CStr, label: &str) -> Result<Option<File>, SandboxError> {
    use std::os::unix::io::{AsRawFd, FromRawFd};
    // SAFETY: `parent` is a valid directory fd and `name` is NUL-terminated.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ENOENT) {
            return Ok(None);
        }
        return Err(SandboxError::Config(format!("invalid or unsupported {label}: {err}")));
    }
    // SAFETY: `fd` is a newly opened owned file descriptor.
    Ok(Some(unsafe { File::from_raw_fd(fd) }))
}

#[cfg(unix)]
fn create_private_git_dir(staging_dir: &Path, stamp: &str) -> Result<PathBuf, SandboxError> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = staging_dir.join(format!(".git-safe-{stamp}"));
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    builder.create(&dir).map_err(|e| SandboxError::Io(format!("create isolated git dir {}: {e}", dir.display())))?;
    Ok(dir)
}

#[cfg(unix)]
fn open_dir_nofollow(parent: &File, name: &std::ffi::CStr, label: &str) -> Result<File, SandboxError> {
    use std::os::unix::io::{AsRawFd, FromRawFd};
    // SAFETY: `parent` is a valid directory fd and `name` is NUL-terminated.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(SandboxError::Config(format!(
            "invalid or unsupported {label}: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: `fd` is a newly opened owned file descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(unix)]
fn read_regular_nofollow(
    parent: &File,
    name: &std::ffi::CStr,
    limit: usize,
    label: &str,
) -> Result<Vec<u8>, SandboxError> {
    use std::os::unix::io::{AsRawFd, FromRawFd};
    // Open non-blocking so a hostile FIFO at `.git/config` or `.git/HEAD`
    // cannot stall the daemon worker before the `S_IFREG` check below.
    // SAFETY: `parent` is a valid directory fd and `name` is NUL-terminated.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(SandboxError::Config(format!("open {label}: {}", std::io::Error::last_os_error())));
    }
    // SAFETY: `fd` is a newly opened owned file descriptor.
    let file = unsafe { File::from_raw_fd(fd) };
    let meta = file.metadata().map_err(|e| SandboxError::Io(format!("stat {label}: {e}")))?;
    if !meta.is_file() {
        return Err(SandboxError::Config(format!("{label} must be a regular file")));
    }
    let mut out = Vec::new();
    file.take((limit + 1) as u64).read_to_end(&mut out).map_err(|e| SandboxError::Io(format!("read {label}: {e}")))?;
    if out.len() > limit {
        return Err(SandboxError::Config(format!("{label} exceeds maximum supported size")));
    }
    Ok(out)
}

#[cfg(unix)]
fn optional_entry_is_regular(parent: &File, name: &std::ffi::CStr, label: &str) -> Result<bool, SandboxError> {
    use std::os::unix::io::AsRawFd;
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `parent` is a valid directory fd and `name` is NUL-terminated.
    if unsafe { libc::fstatat(parent.as_raw_fd(), name.as_ptr(), st.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ENOENT) {
            return Ok(false);
        }
        return Err(SandboxError::Io(format!("stat {label}: {err}")));
    }
    // SAFETY: `fstatat` succeeded.
    if (unsafe { st.assume_init() }.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return Err(SandboxError::Config(format!("unsupported non-regular git metadata entry '{label}'")));
    }
    Ok(true)
}

fn parse_head_branch_ref(head_bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(head_bytes);
    let trimmed = text.trim();
    match trimmed.strip_prefix("ref:") {
        Some(rest) if rest.trim().starts_with("refs/heads/") => rest.trim().to_string(),
        _ => String::new(),
    }
}

fn parse_safe_git_format(config_bytes: &[u8]) -> Result<GitObjectFormat, SandboxError> {
    let text = String::from_utf8_lossy(config_bytes);
    let (mut section, mut version, mut format) = (String::new(), 0u32, GitObjectFormat::Sha1);
    for raw in text.lines() {
        let line = raw.split(['#', ';']).next().unwrap_or("").trim();
        if let Some(sec) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = sec.trim().to_ascii_lowercase();
        } else if let Some((k, v)) = line.split_once('=') {
            apply_git_config_entry(&section, k.trim(), v.trim(), &mut version, &mut format)?;
        }
    }
    Ok(if version == 0 { GitObjectFormat::Sha1 } else { format })
}

fn apply_git_config_entry(
    section: &str,
    raw_key: &str,
    raw_val: &str,
    version: &mut u32,
    format: &mut GitObjectFormat,
) -> Result<(), SandboxError> {
    let (key, val) = (raw_key.to_ascii_lowercase(), raw_val.to_ascii_lowercase());
    if section == "core" && key == "repositoryformatversion" {
        *version = parse_repo_format_version(&val)?;
    } else if section == "extensions" {
        *format = parse_git_extension(&key, &val)?;
    }
    Ok(())
}

fn parse_repo_format_version(val: &str) -> Result<u32, SandboxError> {
    let version = val.parse::<u32>().map_err(|_| SandboxError::Config("invalid repositoryformatversion".into()))?;
    if version > 1 {
        return Err(SandboxError::Config(format!("unsupported Git repositoryformatversion {version}")));
    }
    Ok(version)
}

fn parse_git_extension(key: &str, val: &str) -> Result<GitObjectFormat, SandboxError> {
    if key == "objectformat" {
        return match val {
            "sha1" => Ok(GitObjectFormat::Sha1),
            "sha256" => Ok(GitObjectFormat::Sha256),
            _ => Err(SandboxError::Config(format!("unsupported Git objectformat '{val}'"))),
        };
    }
    Err(SandboxError::Config(format!(
        "cloning a Git repository with extension '{key}' into sandbox is not supported; mount the folder instead"
    )))
}

#[cfg(all(test, unix))]
#[path = "clone_git_tests.rs"]
mod tests;
