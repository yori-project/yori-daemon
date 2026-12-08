//! Real git in a repository of its own, for the shell lines' tests: each
//! exec is run here as the daemon would run it, with no settings but the
//! test's own.

use crate::{Exec, ExecOutput};
use bytes::Bytes;
use std::io::Write as _;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

/// The environment every git here runs in.
const ENV: [(&str, &str); 6] = [
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_SYSTEM", "/dev/null"),
    ("GIT_AUTHOR_NAME", "t"),
    ("GIT_AUTHOR_EMAIL", "t@example.invalid"),
    ("GIT_COMMITTER_NAME", "t"),
    ("GIT_COMMITTER_EMAIL", "t@example.invalid"),
];

/// A new repository on `main`, removed when dropped.
pub struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    pub fn new() -> Repo {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir =
            std::env::temp_dir().join(format!("yori-git-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let repo = Repo(dir.canonicalize().unwrap());
        repo.git(&["init", "-q", "-b", "main"]);
        repo
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Write `name` (from the top) with `bytes`.
    pub fn write(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.0.join(name), bytes).unwrap();
    }

    /// Run git here; its stdout. Panics if it fails.
    pub fn git(&self, args: &[&str]) -> Vec<u8> {
        let out = Command::new("git").current_dir(&self.0).args(args).envs(ENV).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        out.stdout
    }

    /// `git` with its output as trimmed text.
    pub fn says(&self, args: &[&str]) -> String {
        String::from_utf8_lossy(&self.git(args)).trim().to_string()
    }

    /// The paths in the index.
    pub fn staged(&self) -> Vec<String> {
        self.git(&["ls-files", "-z"])
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| String::from_utf8_lossy(p).into_owned())
            .collect()
    }
}

/// Run `exec` here as the daemon would: its argv, its environment and
/// its input; nothing cut.
pub fn run(exec: &Exec) -> ExecOutput {
    let mut cmd = Command::new(&exec.argv[0]);
    cmd.args(&exec.argv[1..]).envs(ENV).envs(exec.env.iter().map(|(k, v)| (k, v)));
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let stdin = exec.stdin.clone().unwrap_or_default();
    let mut pipe = child.stdin.take().unwrap();
    let feeding = std::thread::spawn(move || {
        let _ = pipe.write_all(&stdin);
    });
    let out = child.wait_with_output().unwrap();
    feeding.join().unwrap();
    ExecOutput {
        code: out.status.code().map(|c| c as u32),
        signal: out.status.signal().map(|s| s as u32),
        timed_out: false,
        stdout: Bytes::from(out.stdout),
        stderr: Bytes::from(out.stderr),
        stdout_cut: false,
        stderr_cut: false,
    }
}
