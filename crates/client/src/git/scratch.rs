//! Scratch repositories and exec outputs for the git menu's tests: a
//! repository with a commit, a bare remote reached by a `file://` URL, a
//! second clone of it, and a remote nothing answers at.

use super::action::Action;
use super::changes::{Changes, ChangesRead, Compare, Write, changes_exec, parse_changes};
use super::testing::{Repo, run};
use crate::ExecOutput;
use bytes::Bytes;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// An exec's output that exited with `code`.
pub(crate) fn output(code: u32, stdout: &str, stderr: &str) -> ExecOutput {
    ExecOutput {
        code: Some(code),
        signal: None,
        timed_out: false,
        stdout: Bytes::copy_from_slice(stdout.as_bytes()),
        stderr: Bytes::copy_from_slice(stderr.as_bytes()),
        stdout_cut: false,
        stderr_cut: false,
    }
}

/// The output of an exec ended at its timeout.
pub(crate) fn ended() -> ExecOutput {
    ExecOutput { code: None, timed_out: true, ..output(0, "", "") }
}

/// A repository with one commit (`README`, "hello").
pub(crate) fn committed() -> Repo {
    let repo = Repo::new();
    repo.write("README", b"hello\n");
    repo.git(&["add", "README"]);
    repo.git(&["commit", "-q", "-m", "first"]);
    repo
}

/// The changes view's read of `repo`, through real git.
pub(crate) fn read(repo: &Repo, compare: Compare) -> Changes {
    let out = run(&changes_exec(repo.path(), &compare));
    match parse_changes(&out, &compare) {
        Ok(ChangesRead::Repository(c)) => *c,
        other => panic!("{other:?}: {}", String::from_utf8_lossy(&out.stderr)),
    }
}

/// Run `action` in `repo` as the changes view does, as a [`Write`]; what
/// it said.
pub(crate) fn act(repo: &Repo, action: &Action) -> Result<String, String> {
    let write = Write::Action(action.clone());
    write.parse(&run(&write.exec(repo.path()).unwrap()))
}

/// A bare repository to be a remote, removed when dropped.
pub(crate) struct Bare(PathBuf);

impl Drop for Bare {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Bare {
    pub(crate) fn new() -> Bare {
        static N: AtomicU64 = AtomicU64::new(0);
        let name = format!("yori-git-bare-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed));
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bare = Bare(dir.canonicalize().unwrap());
        let made = std::process::Command::new("git")
            .args(["init", "-q", "--bare", "-b", "main"])
            .arg(&bare.0)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        bare
    }

    /// Its `file://` URL.
    pub(crate) fn url(&self) -> String {
        format!("file://{}", self.0.display())
    }

    /// A repository with one commit whose `main` is published here, as `origin`.
    pub(crate) fn published(&self) -> Repo {
        let repo = committed();
        repo.git(&["remote", "add", "origin", &self.url()]);
        repo.git(&["push", "-q", "-u", "origin", "main"]);
        repo
    }

    /// Another repository with this as `origin`, on its `main`.
    pub(crate) fn cloned(&self) -> Repo {
        let repo = Repo::new();
        repo.git(&["remote", "add", "origin", &self.url()]);
        repo.git(&["fetch", "-q", "origin"]);
        repo.git(&["reset", "-q", "--hard", "origin/main"]);
        repo.git(&["branch", "-q", "-u", "origin/main"]);
        repo
    }
}

/// A remote's URL nothing answers at: a port on this machine that was
/// open a moment ago and is closed now.
pub(crate) fn unreachable_url() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    format!("ssh://127.0.0.1:{port}/x.git")
}
