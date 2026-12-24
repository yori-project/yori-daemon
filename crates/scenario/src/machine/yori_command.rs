//! The real `yori` run against a machine, as a person at its command line
//! would, and how it ended.

use super::Machine;
use super::settings::path_for;
use crate::client::{self};
use crate::wait::PROCESS_TIMEOUT;
use anyhow::{Context as _, Result, bail};
use std::time::Duration;

impl Machine {
    /// Run `yori <args>` here as the harness (no window: a command that
    /// prints and exits), with this machine's home and a clean
    /// environment, while its daemon is up; what it printed. Fails if it
    /// fails, or takes longer than a process may ([`PROCESS_TIMEOUT`]).
    pub(crate) async fn runs_yori(&self, args: &[&str]) -> Result<String> {
        if !self.is_up() {
            bail!("{}'s daemon isn't running, so the harness can't run yori there", self.name());
        }
        let bin = crate::paths::yori_binary().await?;
        let home = self.home();
        let run = tokio::process::Command::new(&bin)
            .args(args)
            .env_clear()
            // The short timers, as the harness (`yori_proto::timers`), and the mark
            // of a test's daemon, which alone takes them.
            .envs(yori_proto::timers::pass_on())
            .env(yori_proto::test_started::TEST_STARTED_VAR, "1")
            .envs(self.releases_env())
            .env("YORI_HOME", home)
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin")
            .env("SHELL", self.shell())
            .current_dir(home)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output();
        let shown = format!("yori {}", args.join(" "));
        let out = match tokio::time::timeout(PROCESS_TIMEOUT, run).await {
            Ok(out) => out.with_context(|| format!("running {shown} on {}", self.name()))?,
            Err(_) => bail!("{shown} on {} didn't end within {}", self.name(), client::secs(PROCESS_TIMEOUT)),
        };
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if !out.status.success() {
            bail!("{shown} on {} failed ({}):\n{said}", self.name(), out.status);
        }
        Ok(said)
    }

    /// Run `yori <args>` here, outside every terminal (a person's own
    /// script, as the harness: this machine's home, a clean environment),
    /// and say how it ended: its exit code and what it printed, whatever
    /// the code (scripts branch on it). Fails only if it
    /// can't be run or doesn't end within `within`, or if no daemon runs
    /// and it is a command that would start one (all but `yori stop`).
    pub async fn yori(&self, args: &[&str], within: Duration) -> Result<Said> {
        let what = format!("runs `yori {}` outside every terminal", args.join(" "));
        self.0
            .steps
            .record(
                &self.0.name,
                what,
                self.yori_said(args.iter().map(|a| a.to_string()).collect(), Vec::new(), within),
            )
            .await
    }

    /// [`Machine::yori`]'s work, apart from its step: for a run started
    /// alongside other steps (`tokio::spawn`), recorded once it ends.
    pub fn yori_in_background(&self, args: &[&str], within: Duration) -> tokio::task::JoinHandle<Result<Said>> {
        self.yori_with_in_background(args, &[], within)
    }

    /// As [`Machine::yori_in_background`], with `env` too (a test setting).
    pub fn yori_with_in_background(
        &self,
        args: &[&str],
        env: &[(&str, &str)],
        within: Duration,
    ) -> tokio::task::JoinHandle<Result<Said>> {
        let (me, args) = (self.clone(), args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        let env: Vec<(String, String)> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        tokio::spawn(async move { me.yori_said(args, env, within).await })
    }

    async fn yori_said(&self, args: Vec<String>, env: Vec<(String, String)>, within: Duration) -> Result<Said> {
        if !self.is_up() && !never_starts_a_daemon(&args) {
            bail!("{}'s daemon isn't running, so the harness can't run yori there", self.name());
        }
        let bin = crate::paths::yori_binary().await?;
        let run = self.yori_command(&bin, &args, env).output();
        let shown = format!("yori {}", args.join(" "));
        let out = match tokio::time::timeout(within, run).await {
            Ok(out) => out.with_context(|| format!("running {shown} on {}", self.name()))?,
            Err(_) => bail!("{shown} on {} didn't end within {}", self.name(), crate::client::secs(within)),
        };
        Ok(Said {
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    pub(super) fn yori_command(
        &self,
        bin: &std::path::Path,
        args: &[String],
        env: Vec<(String, String)>,
    ) -> tokio::process::Command {
        let home = self.home();
        let mut command = tokio::process::Command::new(bin);
        command
            .args(args)
            .env_clear()
            // The short timers, as the harness (`yori_proto::timers`), and the mark
            // of a test's daemon, which alone takes them.
            .envs(yori_proto::timers::pass_on())
            .env(yori_proto::test_started::TEST_STARTED_VAR, "1")
            .envs(self.releases_env())
            .envs(env)
            .env("YORI_HOME", home)
            .env("HOME", home)
            .env("PATH", path_for(home))
            .env("SHELL", self.shell())
            .current_dir(home)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        command
    }
}

/// The commands that never start a daemon, which the harness so runs while
/// none runs: every other `yori` starts one of its own then.
const NEVER_STARTING_A_DAEMON: [&str; 1] = ["stop"];

fn never_starts_a_daemon(args: &[String]) -> bool {
    args.first().is_some_and(|command| NEVER_STARTING_A_DAEMON.contains(&command.as_str()))
}

/// How a `yori` the harness ran ended ([`Machine::yori`]).
#[derive(Debug, Clone)]
pub struct Said {
    /// Its exit code (`None`: a signal ended it).
    pub code: Option<i32>,
    /// What it printed on stdout.
    pub stdout: String,
    /// What it printed on stderr.
    pub stderr: String,
}

impl Said {
    /// What it printed: its stdout, then its stderr.
    pub fn printed(&self) -> String {
        format!("{}{}", self.stdout, self.stderr)
    }

    /// It ended with `code`, else an error saying what it printed.
    pub fn exited(&self, code: i32) -> Result<&Said> {
        if self.code != Some(code) {
            bail!("expected exit code {code}, got {:?}\nstdout:\n{}\nstderr:\n{}", self.code, self.stdout, self.stderr);
        }
        Ok(self)
    }

    /// Its stdout as the one JSON object `--json` prints.
    pub fn json(&self) -> Result<serde_json::Value> {
        serde_json::from_str(self.stdout.trim())
            .with_context(|| format!("stdout isn't one JSON object:\n{}\nstderr:\n{}", self.stdout, self.stderr))
    }
}
