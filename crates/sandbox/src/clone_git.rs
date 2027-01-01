//! Safe isolated `GIT_DIR` construction for host-side project cloning.
//!
//! Builds a temporary private Git metadata directory with a clean, hardcoded
//! config so host `git status` and `git bundle` never read an untrusted
//! repository's `.git/config` (blocking `filter.*.clean`, `filter.*.process`,
//! `core.fsmonitor`, `core.sshCommand`, `diff.*.textconv`, and `include.*`).

#[cfg(unix)]
use crate::clone_fs::{
    DevIno, ensure_entry_absent, file_dev_ino, open_dir_nofollow, open_optional_dir_nofollow,
    optional_entry_is_regular, path_dev_ino_nofollow, read_regular_nofollow,
};
#[cfg(unix)]
use crate::clone_pack::fd_real_path;
use crate::provider::SandboxError;
use std::fs::{self, File};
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
/// with a sanitized config; keeps the verified `.git` directory descriptor open
/// across packaging and is automatically removed on drop.
pub(crate) struct IsolatedGitDir {
    dir: PathBuf,
    status_probe: PathBuf,
    head_ref: String,
    #[cfg(unix)]
    pinned: PinnedGitIdentity,
}

#[cfg(unix)]
struct PinnedGitIdentity {
    git_fd: File,
    real_source: PathBuf,
    real_git: PathBuf,
    git_dev_ino: DevIno,
    objects_dev_ino: DevIno,
    refs_dev_ino: DevIno,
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

    /// Re-verify that neither the pinned worktree nor its `.git/{objects,refs}`
    /// directories were renamed or swapped while packaging ran.
    #[cfg(unix)]
    pub(crate) fn verify_unchanged(&self, source_dir: &File) -> Result<(), SandboxError> {
        if fd_real_path(source_dir)? != self.pinned.real_source
            || fd_real_path(&self.pinned.git_fd)? != self.pinned.real_git
        {
            return Err(SandboxError::Config("repository moved or changed during cloning; refusing archive".into()));
        }
        let reopened_git = open_dir_nofollow(source_dir, c".git", ".git")?;
        if file_dev_ino(&reopened_git)? != self.pinned.git_dev_ino {
            return Err(SandboxError::Config("repository .git was replaced during cloning; refusing archive".into()));
        }
        verify_pinned_subdir(&reopened_git, &self.pinned.real_git, c"objects", "objects", self.pinned.objects_dev_ino)?;
        verify_pinned_subdir(&reopened_git, &self.pinned.real_git, c"refs", "refs", self.pinned.refs_dev_ino)
    }

    #[cfg(not(unix))]
    pub(crate) fn verify_unchanged(&self, _source_dir: &File) -> Result<(), SandboxError> {
        Ok(())
    }

    #[cfg(unix)]
    pub(crate) fn prepare(source_dir: &File, staging_dir: &Path, stamp: &str) -> Result<Self, SandboxError> {
        let (pinned, format, head_bytes) = validate_source_git_dir(source_dir)?;
        let head_ref = parse_head_branch_ref(&head_bytes)?;
        let dir = create_private_git_dir(staging_dir, stamp)?;
        let status_probe = staging_dir.join(format!(".git-status-{stamp}"));
        populate_synthetic_git_dir(&dir, &pinned.git_fd, &pinned.real_git, format, &head_bytes)?;
        Ok(Self { dir, status_probe, head_ref, pinned })
    }

    #[cfg(not(unix))]
    pub(crate) fn prepare(_source_dir: &File, staging_dir: &Path, stamp: &str) -> Result<Self, SandboxError> {
        let _ = (staging_dir, stamp);
        Err(SandboxError::UnsupportedPlatform("isolated git cloning requires Unix".into()))
    }
}

#[cfg(unix)]
fn verify_pinned_subdir(
    reopened_git: &File,
    real_git: &Path,
    cname: &std::ffi::CStr,
    name: &str,
    expected: DevIno,
) -> Result<(), SandboxError> {
    let sub = open_dir_nofollow(reopened_git, cname, name)?;
    let by_path = path_dev_ino_nofollow(&real_git.join(name))?;
    if file_dev_ino(&sub)? != expected || by_path != expected {
        return Err(SandboxError::Config(format!("repository .git/{name} changed during cloning; refusing archive")));
    }
    Ok(())
}

#[cfg(unix)]
fn validate_source_git_dir(source_dir: &File) -> Result<(PinnedGitIdentity, GitObjectFormat, Vec<u8>), SandboxError> {
    ensure_entry_absent(
        source_dir,
        c".gitmodules",
        "cloning a Git repository with submodules into sandbox is not supported; mount the folder instead",
    )?;
    let git_fd = open_dir_nofollow(source_dir, c".git", ".git")?;
    let (real_source, real_git) = (fd_real_path(source_dir)?, fd_real_path(&git_fd)?);
    if real_git != real_source.join(".git") {
        return Err(SandboxError::Config("repository .git changed during validation; refusing to clone".into()));
    }
    let (format, head_bytes) = read_git_format_and_head(&git_fd)?;
    let (objects_dev_ino, refs_dev_ino) = verify_git_dirs(&git_fd)?;
    let git_dev_ino = file_dev_ino(&git_fd)?;
    let pinned = PinnedGitIdentity { git_fd, real_source, real_git, git_dev_ino, objects_dev_ino, refs_dev_ino };
    Ok((pinned, format, head_bytes))
}

#[cfg(unix)]
fn read_git_format_and_head(git_fd: &File) -> Result<(GitObjectFormat, Vec<u8>), SandboxError> {
    let format = parse_safe_git_format(&read_regular_nofollow(git_fd, c"config", MAX_CONFIG_BYTES, ".git/config")?)?;
    let head_bytes = read_regular_nofollow(git_fd, c"HEAD", MAX_HEAD_BYTES, ".git/HEAD")?;
    Ok((format, head_bytes))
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
            "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = false\n\tprecomposeUnicode = true\n\tfsmonitor = false\n\thooksPath = /dev/null\n"
        }
        GitObjectFormat::Sha256 => {
            "[core]\n\trepositoryformatversion = 1\n\tfilemode = true\n\tbare = false\n\tprecomposeUnicode = true\n\tfsmonitor = false\n\thooksPath = /dev/null\n[extensions]\n\tobjectformat = sha256\n"
        }
    };
    fs::write(dst.join("config"), config).map_err(|e| SandboxError::Io(format!("write isolated git config: {e}")))?;
    fs::write(dst.join("HEAD"), head_bytes).map_err(|e| SandboxError::Io(format!("write isolated git HEAD: {e}")))?;
    link_git_entries(dst, git_fd, real_git)?;
    link_optional_shared_indexes(dst, git_fd, real_git)?;
    copy_optional_exclude(dst, git_fd)
}

#[cfg(unix)]
fn link_git_entries(dst: &Path, git_fd: &File, real_git: &Path) -> Result<(), SandboxError> {
    for dir_name in ["objects", "refs"] {
        std::os::unix::fs::symlink(real_git.join(dir_name), dst.join(dir_name))
            .map_err(|e| SandboxError::Io(format!("link isolated git {dir_name}: {e}")))?;
    }
    for (cname, name) in [(c"packed-refs", "packed-refs"), (c"index", "index")] {
        if optional_entry_is_regular(git_fd, cname, name)? {
            std::os::unix::fs::symlink(real_git.join(name), dst.join(name))
                .map_err(|e| SandboxError::Io(format!("link isolated git {name}: {e}")))?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn link_optional_shared_indexes(dst: &Path, git_fd: &File, real_git: &Path) -> Result<(), SandboxError> {
    let entries = fs::read_dir(real_git).map_err(|e| SandboxError::Io(format!("read {}: {e}", real_git.display())))?;
    for entry in entries {
        let entry = entry.map_err(|e| SandboxError::Io(format!("read {}: {e}", real_git.display())))?;
        let fname = entry.file_name();
        let Some(name) = fname.to_str() else { continue };
        if !is_shared_index_name(name) {
            continue;
        }
        let cname = std::ffi::CString::new(name)
            .map_err(|_| SandboxError::Config(format!("invalid shared index name '{name}'")))?;
        if optional_entry_is_regular(git_fd, &cname, name)? {
            std::os::unix::fs::symlink(real_git.join(name), dst.join(name))
                .map_err(|e| SandboxError::Io(format!("link isolated git {name}: {e}")))?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn is_shared_index_name(name: &str) -> bool {
    name.strip_prefix("sharedindex.")
        .is_some_and(|hex| matches!(hex.len(), 40 | 64) && hex.bytes().all(|b| b.is_ascii_hexdigit()))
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
fn verify_git_dirs(git_fd: &File) -> Result<(DevIno, DevIno), SandboxError> {
    ensure_entry_absent(
        git_fd,
        c"modules",
        "cloning a Git repository with submodules into sandbox is not supported; mount the folder instead",
    )?;
    ensure_entry_absent(
        git_fd,
        c"shallow",
        "cloning a shallow Git repository into sandbox is not supported; run `git fetch --unshallow` first or mount the folder instead",
    )?;
    let objects_fd = open_dir_nofollow(git_fd, c"objects", ".git/objects")?;
    let refs_fd = open_dir_nofollow(git_fd, c"refs", ".git/refs")?;
    if let Some(info_fd) = open_optional_dir_nofollow(&objects_fd, c"info", ".git/objects/info")? {
        ensure_entry_absent(
            &info_fd,
            c"alternates",
            "cloning a Git repository with object alternates into sandbox is not supported; mount the folder instead",
        )?;
    }
    Ok((file_dev_ino(&objects_fd)?, file_dev_ino(&refs_fd)?))
}

pub(crate) const CLONE_STAGING_MARKER: &str = ".yori-clone-staging";
pub(crate) const CLONE_STAGING_MARKER_CONTENT: &[u8] = b"yori-clone-staging\n";

#[cfg(unix)]
fn create_private_git_dir(staging_dir: &Path, stamp: &str) -> Result<PathBuf, SandboxError> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = staging_dir.join(format!(".git-safe-{stamp}"));
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    builder.create(&dir).map_err(|e| SandboxError::Io(format!("create isolated git dir {}: {e}", dir.display())))?;
    fs::write(dir.join(CLONE_STAGING_MARKER), CLONE_STAGING_MARKER_CONTENT)
        .map_err(|e| SandboxError::Io(format!("write isolated git dir marker in {}: {e}", dir.display())))?;
    Ok(dir)
}

fn parse_head_branch_ref(head_bytes: &[u8]) -> Result<String, SandboxError> {
    let text = std::str::from_utf8(head_bytes).map_err(|_| {
        SandboxError::Config(
            "repository HEAD contains a non-UTF-8 branch name; switch to a UTF-8 branch or mount the folder instead"
                .into(),
        )
    })?;
    let line = text.strip_suffix('\n').unwrap_or(text);
    let line = line.strip_suffix('\r').unwrap_or(line);
    Ok(match line.strip_prefix("ref: ") {
        Some(rest) if rest.starts_with("refs/heads/") => rest.to_string(),
        _ => String::new(),
    })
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

#[cfg(all(test, unix))]
#[path = "clone_git_tests.rs"]
mod tests;
