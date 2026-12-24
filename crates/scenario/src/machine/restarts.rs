//! A machine's daemon restarted onto a new build, crashing and starting again,
//! and a simulated reboot.

use super::reachable;
use super::settings::path_for;
use super::starting::{Launch, start_daemon, tmp_dir};
use super::stopping::stop_daemon;
use super::taking_on::RestartedFrom;
use super::{DAEMON_START_TIMEOUT, GIT_ISOLATION, Kind, Machine, Process, RESTART_TIMEOUT, Said};
use crate::client::{self};
use crate::holders;
use crate::wait::PROCESS_TIMEOUT;
use anyhow::{Context as _, Result, bail};
use std::path::Path;
use std::process::Stdio;

/// How `yori restart` ends when no daemon can hand over to it (it installs
/// anyway): an interface every release keeps.
const NO_DAEMON_HANDS_OVER: i32 = 3;

// Steps: what happens to the machine itself.
impl Machine {
    /// Restart the daemon onto a new build, as `just install` does: a copy
    /// of `yori` that differs in a few unused bytes (so it is another build
    /// that behaves the same) runs `yori restart`. The old daemon saves
    /// its screens and hands over; the new one adopts the holders.
    pub async fn restarts_onto_a_new_build(&self) -> Result<()> {
        let what = "restarts its daemon onto a new build (`yori restart`, as `just install` does)".to_string();
        let step = async {
            self.restart_onto_new_build(&[]).await?;
            self.listened_only_on_loopback().await?;
            self.reached_again().await
        };
        self.0.steps.record(&self.0.name, what, step).await
    }

    /// A daemon that started again listens on a port of its own (the OS
    /// picks one each time): if other machines reached this one before, the
    /// run's network passes what reaches it on to the new port, once the
    /// new daemon says it listens (it does as soon as it trusts anyone;
    /// within the daemon's start).
    pub(crate) async fn reached_again(&self) -> Result<()> {
        if self.endpoint().is_none() {
            return Ok(());
        }
        let learnt = crate::wait::poll(DAEMON_START_TIMEOUT, || async {
            match self.learns_its_endpoint().await {
                Ok(None) => Err(()),
                Ok(Some(_)) => Ok(Ok(())),
                Err(e) => Ok(Err(e)),
            }
        })
        .await;
        match learnt {
            Ok(learnt) => learnt,
            Err(()) => {
                bail!("{}'s daemon didn't listen again within {}", self.0.name, client::secs(DAEMON_START_TIMEOUT))
            }
        }
    }

    /// The daemon is killed (SIGKILL): no screens are saved. Programs keep
    /// running in their holders.
    pub async fn daemon_crashes(&self) -> Result<()> {
        let what = "has its daemon crash (SIGKILL)".to_string();
        self.0.steps.record(&self.0.name, what, self.crash()).await
    }

    /// Start the daemon again (after a crash), on the latest build.
    pub async fn daemon_starts_again(&self) -> Result<()> {
        let what = "starts its daemon again".to_string();
        let step = async {
            self.start_again().await?;
            self.listened_only_on_loopback().await?;
            self.reached_again().await
        };
        self.0.steps.record(&self.0.name, what, step).await
    }

    /// A simulated reboot: its daemon and every one of its
    /// holders are killed (SIGKILL), so every program is gone without
    /// ending by itself, then its daemon starts afresh. Only this machine's
    /// own processes, found by its scratch home; the shipped `yori` has no
    /// switch for this.
    pub async fn reboots(&self) -> Result<()> {
        let what = "reboots (simulated: its daemon and holders are killed, then its daemon starts afresh)".to_string();
        let step = async {
            self.reboot().await?;
            self.listened_only_on_loopback().await
        };
        self.0.steps.record(&self.0.name, what, step).await
    }

    async fn reboot(&self) -> Result<()> {
        self.crash().await?;
        let home = self.0.home.clone();
        let holders = holders::find(&home).await;
        for pid in &holders {
            if let Ok(pid) = libc::pid_t::try_from(*pid) {
                // SAFETY: kill has no memory effects; a holder of this machine's own home.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
        let gone = || async { if holders::find(&home).await.is_empty() { Ok(()) } else { Err(()) } };
        if crate::wait::poll(PROCESS_TIMEOUT, gone).await.is_err() {
            bail!("{}'s holders were still running {} after SIGKILL", self.0.name, client::secs(PROCESS_TIMEOUT));
        }
        self.start_again().await
    }

    pub(super) fn process(&self) -> Result<&Process> {
        match &self.0.kind {
            Kind::Process(p) => Ok(p),
            Kind::Added(..) => {
                bail!("{} runs its daemon in-process: only a process machine restarts", self.0.name)
            }
        }
    }

    pub(crate) async fn restart_onto_new_build(&self, env: &[(&str, &str)]) -> Result<()> {
        let bin = self.new_build().await?;
        self.restart_onto(&bin, &[], env).await
    }

    /// Its daemon restarts onto `bin` (`yori restart <args>` of it), with
    /// `env` beside what the run gives every daemon, and the harness takes
    /// on the daemon it started, which must be another build.
    pub(crate) async fn restart_onto(&self, bin: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<()> {
        let before = self.status().await?;
        let said = self.runs_yori_restart(bin, args, env).await?;
        let now = self.take_on_restarted_daemon(RestartedFrom::status(&before), Some(bin)).await?;
        if now.build.build == before.build.build {
            bail!("the daemon is still build {} after `yori restart` said: {}", before.build, said.printed());
        }
        Ok(())
    }

    /// `bin restart <args>`, with `env` beside what the run gives every
    /// daemon, run to its end: what it said, which must be a success.
    pub(super) async fn runs_yori_restart(&self, bin: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<Said> {
        let said = self.yori_restart_said(bin, args, env).await?;
        if said.code != Some(0) {
            bail!("`yori restart {}` failed ({:?}): {}", args.join(" "), said.code, said.printed());
        }
        Ok(said)
    }

    /// `bin restart <args>`, with `env` beside what the run gives every
    /// daemon, run to its end: what it said, however it ended.
    async fn yori_restart_said(&self, bin: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<Said> {
        let mut restart = self.starting_a_daemon(bin, env)?;
        restart.arg("restart").args(args);
        let out = restart.stdin(Stdio::null()).kill_on_drop(true).output();
        let out = tokio::time::timeout(RESTART_TIMEOUT, out)
            .await
            .with_context(|| format!("`yori restart` didn't finish within {}", client::secs(RESTART_TIMEOUT)))??;
        Ok(Said {
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    /// `yori restart <args>` of `yori` (another release's) is refused here:
    /// it ends with neither success nor "no daemon can hand over"
    /// ([`NO_DAEMON_HANDS_OVER`]), and the daemon answering afterwards is
    /// the one before, the same process and build. What it said. Were it
    /// not refused, whatever daemon it left is taken on first, so none
    /// outlives the run.
    pub async fn refuses_restarting_onto(&self, yori: &Path, args: &[&str]) -> Result<Said> {
        let what = format!("is asked to restart onto {} (`yori restart {}` of it)", yori.display(), args.join(" "));
        let step = async {
            let before = self.status().await?;
            let said = self.yori_restart_said(yori, args, &[]).await?;
            let shown = format!("`yori restart {}`", args.join(" "));
            let unchanged = match self.status().await {
                Ok(now) => (now.pid, &now.build.build) == (before.pid, &before.build.build),
                Err(_) => false,
            };
            if said.code == Some(0) || !unchanged {
                let taken = self.take_on_restarted_daemon(RestartedFrom::status(&before), Some(yori)).await;
                let left = taken.err().map(|e| format!("\ntaking on the daemon it left failed too: {e:#}"));
                bail!(
                    "{shown} wasn't refused, its daemon left changed: it said {}{}",
                    said.printed(),
                    left.unwrap_or_default()
                );
            }
            if said.code == Some(NO_DAEMON_HANDS_OVER) {
                bail!("{shown} found no daemon to hand over: {}", said.printed());
            }
            Ok(said)
        };
        self.0.steps.record(&self.0.name, what, step).await
    }

    /// `bin`, to run as a command that starts this machine's daemon (`yori
    /// restart`, or any `yori` while none runs): with `env` beside what the
    /// run gives every daemon, the daemon it starts is a test's on the
    /// run's network, in the machine's slice, as the first was.
    pub(super) fn starting_a_daemon(&self, bin: &Path, env: &[(&str, &str)]) -> Result<tokio::process::Command> {
        let mut command = tokio::process::Command::new(bin);
        command
            .env_clear()
            // The short timers, as the harness (`yori_proto::timers`), and the mark
            // of a test's daemon, which alone takes them.
            .envs(yori_proto::timers::pass_on())
            .env(yori_proto::test_started::TEST_STARTED_VAR, "1")
            // What the run gives every daemon, unless `env` says otherwise.
            .envs(self.given_by_the_run())
            .envs(env.iter().copied())
            .env("YORI_HOME", &self.0.home)
            .env("HOME", &self.0.home)
            .env("TMPDIR", tmp_dir(&self.0.home)?)
            .env(yori_proto::test_started::PUT_BASE_VAR, tmp_dir(&self.0.home)?)
            // The daemon it starts is a test's as the first was.
            .envs(reachable::on_the_runs_network(&self.0.home))
            .env("PATH", path_for(&self.0.home))
            .envs(GIT_ISOLATION)
            .env("SHELL", self.shell())
            .env("USER", &self.0.name);
        // So it starts the new daemon in the machine's slice too.
        if let Some(slice) = &self.process()?.slice {
            command.envs(slice.env());
        }
        Ok(command)
    }

    /// Someone restarted this machine's daemon from inside one of its
    /// terminals (`yori restart`, `just install`): the harness takes on
    /// the daemon that started, which it didn't start itself, so it guards
    /// it and stops it at the end like its own. Call once the restart has
    /// said it's done ("restarted onto ...").
    pub async fn takes_on_its_restarted_daemon(&self) -> Result<()> {
        let what = "takes on the daemon `yori restart` started".to_string();
        self.0
            .steps
            .record(&self.0.name, what, async {
                let pid = self.process()?.running.lock().unwrap().as_ref().map(|r| r.pid);
                let pid = pid.with_context(|| format!("{}'s daemon isn't running", self.0.name))?;
                self.take_on_restarted_daemon(RestartedFrom { pid, build: None }, None).await?;
                self.listened_only_on_loopback().await
            })
            .await
    }

    async fn crash(&self) -> Result<()> {
        let p = self.process()?;
        let taken = p.running.lock().unwrap().take();
        let Some(running) = taken else { bail!("{}'s daemon isn't running", self.0.name) };
        // Its own group holds only the daemon: holders are in sessions of their own.
        stop_daemon(running, &p.watchdog).await;
        Ok(())
    }

    async fn start_again(&self) -> Result<()> {
        let p = self.process()?;
        if p.running.lock().unwrap().is_some() {
            bail!("{}'s daemon is already running", self.0.name);
        }
        let bin = p.binary.lock().unwrap().path.clone();
        let launch = Launch { bin: &bin, by: p.started_by, shell: self.shell() };
        let running =
            start_daemon(&self.0.name, &self.0.home, launch, &p.watchdog, p.slice.as_ref(), self.given_by_the_run())
                .await?;
        *p.running.lock().unwrap() = Some(running);
        Ok(())
    }
}
