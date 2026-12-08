//! A machine's daemon stopped by its person (`yori stop`), and started again
//! by the next `yori` they run.

use super::stopping::{Waited, waited_for};
use super::{Machine, Running, Said};
use crate::client::{self};
use crate::wait::PROCESS_TIMEOUT;
use anyhow::{Context as _, Result, bail};
use std::process::Stdio;

// Steps: what happens to the machine itself.
impl Machine {
    /// Its person stopped its daemon (`yori stop`): the harness's own child
    /// exits by itself, with code 0, not by a signal, its socket file gone
    /// and its lock free. The harness waits for that, signalling nothing,
    /// and stops guarding it once it has seen it exit.
    pub async fn daemon_stopped_cleanly(&self) -> Result<()> {
        let what = "has its daemon stop by itself as asked: exited 0, its socket gone, its lock free".to_string();
        self.record_step(what, self.stopped_cleanly()).await
    }

    /// Run `yori <args>` here outside every terminal while no daemon runs,
    /// as a person does after stopping it: it starts a daemon, of the build
    /// that runs it, which the harness takes on, guards and stops at the end
    /// like its own. What it said, which must be a success.
    pub async fn runs_yori_starting_its_daemon(&self, args: &[&str]) -> Result<Said> {
        let what = format!("runs `yori {}` outside every terminal, which starts its daemon", args.join(" "));
        let step = async {
            let said = self.yori_starting_a_daemon(args).await?;
            self.take_on_new_daemon().await?;
            self.listened_only_on_loopback().await?;
            Ok(said)
        };
        self.record_step(what, step).await
    }

    async fn stopped_cleanly(&self) -> Result<()> {
        let p = self.process()?;
        let running = self.its_child_daemon()?;
        let pid = running.pid;
        let waited = waited_for(running, PROCESS_TIMEOUT).await;
        // Guarded until its exit was seen.
        p.watchdog.release(pid);
        let status = match waited {
            Waited::Exited(Some(status)) => status,
            Waited::Exited(None) => bail!("how {}'s daemon (pid {pid}) exited couldn't be read", self.0.name),
            Waited::StillRunning => bail!(
                "{}'s daemon (pid {pid}) was still running {} after it was stopped",
                self.0.name,
                client::secs(PROCESS_TIMEOUT)
            ),
        };
        if status.code() != Some(0) {
            bail!("{}'s daemon (pid {pid}) didn't exit 0 by itself: {status}", self.0.name);
        }
        if self.socket().symlink_metadata().is_ok() {
            bail!("{}'s daemon (pid {pid}) exited but left {}", self.0.name, self.socket().display());
        }
        match &self.0.checks {
            Some(checks) => checks.lock_is_free(&self.0.home),
            None => Ok(()),
        }
    }

    /// Its daemon, taken from the machine, if it is the harness's own
    /// child, whose exit can be read; else left as it is.
    fn its_child_daemon(&self) -> Result<Running> {
        let mut slot = self.process()?.running.lock().unwrap();
        match slot.take() {
            Some(running) if running.child.is_some() => Ok(running),
            Some(running) => {
                let pid = running.pid;
                *slot = Some(running);
                bail!("{}'s daemon (pid {pid}) isn't the harness's child: how it exited can't be read", self.0.name)
            }
            None => bail!("{}'s daemon isn't running", self.0.name),
        }
    }

    async fn yori_starting_a_daemon(&self, args: &[&str]) -> Result<Said> {
        if self.process()?.running.lock().unwrap().is_some() {
            bail!("{}'s daemon is running: a `yori` run now starts none", self.0.name);
        }
        let bin = crate::paths::yori_binary().await?;
        let mut yori = self.starting_a_daemon(&bin, &[])?;
        let run = yori.args(args).current_dir(&self.0.home).stdin(Stdio::null()).kill_on_drop(true).output();
        let shown = format!("yori {}", args.join(" "));
        let out = tokio::time::timeout(PROCESS_TIMEOUT, run)
            .await
            .with_context(|| format!("{shown} didn't end within {}", client::secs(PROCESS_TIMEOUT)))??;
        let said = Said {
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        };
        said.exited(0)?;
        Ok(said)
    }
}
