//! A scratch folder for one test, removed when it ends, and git run in it
//! as the tests need it: away from the machine's own configuration, so a
//! person's `core.autocrlf` or hooks can't make a test pass or fail.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A folder of the test's own, named by the test and the process (nextest
/// runs each test in a process of its own; `cargo test` names keep them
/// apart in one).
pub struct Scratch {
    pub path: PathBuf,
}

impl Scratch {
    pub fn new(name: &str) -> Scratch {
        let path = std::env::temp_dir().join(format!("yori-pins-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        // Canonical, so paths git prints (macOS's /var is /private/var)
        // compare equal to ours.
        Scratch { path: path.canonicalize().unwrap() }
    }

    /// Write `bytes` to `relative`, making its folders.
    pub fn write(&self, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = self.path.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    /// A new git repository at `relative`, with a commit of what `files`
    /// holds (path, bytes, executable).
    pub fn repository(&self, relative: &str, files: &[(&str, &[u8], bool)]) -> PathBuf {
        let repo = self.path.join(relative);
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "--quiet", "--initial-branch=main"]);
        for (path, bytes, executable) in files {
            let written = self.write(&format!("{relative}/{path}"), bytes);
            if *executable {
                make_executable(&written);
            }
        }
        git(&repo, &["add", "--all"]);
        git(&repo, &["commit", "--quiet", "--message", "files"]);
        repo
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Run git in `dir`, returning its standard output; a failure fails the test.
pub fn git(dir: &Path, args: &[&str]) -> Vec<u8> {
    let out = git_command(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?} in {}: {}", dir.display(), String::from_utf8_lossy(&out.stderr));
    out.stdout
}

/// git in `dir`, with no system or global configuration and a fixed author.
pub fn git_command(dir: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com");
    for var in crate::git_fence::GIT_LOCAL_ENV_VARS {
        command.env_remove(var);
    }
    command
}

pub fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}
