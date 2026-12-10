//! Taking on the daemon a restart left: a new process `yori restart`
//! started, or the same one restarted in place where its service manager
//! started it. The harness guards it and stops it at the end like its own.

use super::starting::StartedBy;
use super::stopping::wait_daemon;
use super::{Binary, DAEMON_START_TIMEOUT, Machine, RESTART_TIMEOUT, Running};
use crate::client::{self};
use crate::holders;
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};
use yori_proto::DaemonStatus;

/// The daemon a restart began from: its pid, and its build where the
/// harness asked it before the restart.
#[derive(Debug, Clone, Copy)]
pub(super) struct RestartedFrom<'a> {
    pub pid: u32,
    pub build: Option<&'a str>,
}

impl<'a> RestartedFrom<'a> {
    /// The daemon that answered `status` before the restart.
    pub(super) fn status(status: &'a DaemonStatus) -> Self {
        RestartedFrom { pid: status.pid, build: Some(&status.build.build) }
    }
}

impl Machine {
    /// The daemon a restart from `from` left, taken on, and what it
    /// answers: restarted in place where its service manager started it
    /// (the same pid; its manager starts `service_starts` from now on, else
    /// what it runs now), else the new process the restart started.
    pub(super) async fn take_on_restarted_daemon(
        &self,
        from: RestartedFrom<'_>,
        service_starts: Option<&Path>,
    ) -> Result<DaemonStatus> {
        match self.process()?.started_by {
            StartedBy::ServiceManager => self.take_on_daemon_restarted_in_place(from, service_starts).await,
            StartedBy::Yori => self.take_on_new_daemon().await,
        }
    }

    /// The old daemon handed over and exits by itself; the new one (started
    /// by `yori restart`, in its own session, so its group is its pid) is
    /// guarded from now on.
    pub(super) async fn take_on_new_daemon(&self) -> Result<DaemonStatus> {
        let p = self.process()?;
        let old = p.running.lock().unwrap().take();
        let old_pid = old.as_ref().map(|r| r.pid);
        if let Some(old) = old {
            p.watchdog.release(old.pid);
            if !wait_daemon(old, RESTART_TIMEOUT).await {
                bail!("the old daemon was still running {} after handing over", client::secs(RESTART_TIMEOUT));
            }
        }
        // The next daemon may take a moment to listen (an update fetches
        // and checks its release first): asked until it answers.
        let now = crate::wait::poll(DAEMON_START_TIMEOUT, || self.status()).await?;
        if Some(now.pid) == old_pid {
            bail!("the daemon {} didn't restart", now.pid);
        }
        // The pid its lock file names (the daemon's interface for tests);
        // that the lock is held is the end's to check, if it knows how.
        let written = written_pid(&self.0.home);
        if written != Some(now.pid) {
            bail!("the daemon answering is pid {}, but the home's daemon.lock names {written:?}", now.pid);
        }
        if let Some(checks) = &self.0.checks {
            checks.holds_its_lock(&self.0.home, now.pid)?;
        }
        p.watchdog.guard(now.pid)?;
        let cmdline = holders::command_line(now.pid);
        // It runs the binary that restarted it: the next start does too.
        if let Some(exe) = exe_of(cmdline.as_deref()) {
            *p.binary.lock().unwrap() = Binary::at(exe).await;
        }
        *p.running.lock().unwrap() = Some(Running { pid: now.pid, child: None, cmdline, logging: Vec::new() });
        Ok(now)
    }

    /// Its daemon, which its service manager started, restarted in place
    /// from `from`: the same process answers, as another build where
    /// `from` says which it was. A daemon the harness took on rather than
    /// started is known by its command line from now on, which the exec
    /// changed.
    async fn take_on_daemon_restarted_in_place(
        &self,
        from: RestartedFrom<'_>,
        service_starts: Option<&Path>,
    ) -> Result<DaemonStatus> {
        let p = self.process()?;
        let now = self.restarted_in_place(from).await?;
        if let Some(checks) = &self.0.checks {
            checks.holds_its_lock(&self.0.home, now.pid)?;
        }
        let cmdline = holders::command_line(now.pid);
        let starts = service_starts.map(Path::to_path_buf).or_else(|| exe_of(cmdline.as_deref()));
        if let Some(starts) = starts {
            *p.binary.lock().unwrap() = Binary::at(starts).await;
        }
        if let Some(running) = p.running.lock().unwrap().as_mut().filter(|r| r.child.is_none()) {
            running.cmdline = cmdline;
        }
        Ok(now)
    }

    /// What its daemon answers once it has restarted in place from `from`:
    /// the same pid, and another build where `from` knows the one before.
    async fn restarted_in_place(&self, from: RestartedFrom<'_>) -> Result<DaemonStatus> {
        let restarted = || async {
            match self.status().await {
                Ok(now) if from.build.is_some_and(|before| before == now.build.build) => {
                    Err(format!("it still answers as {}", now.build))
                }
                Ok(now) => Ok(now),
                Err(e) => Err(format!("{e:#}")),
            }
        };
        let now = crate::wait::poll(DAEMON_START_TIMEOUT, restarted).await.map_err(|why| {
            anyhow::anyhow!(
                "{}'s daemon didn't restart in place within {}: {why}",
                self.0.name,
                client::secs(DAEMON_START_TIMEOUT)
            )
        })?;
        if now.pid != from.pid {
            bail!(
                "{}'s daemon was pid {} and is pid {} now: it didn't restart in place",
                self.0.name,
                from.pid,
                now.pid
            );
        }
        Ok(now)
    }
}

/// The program a command line runs, when it names it by its full path.
fn exe_of(cmdline: Option<&str>) -> Option<PathBuf> {
    cmdline.and_then(|l| l.split(' ').next()).filter(|e| e.starts_with('/')).map(PathBuf::from)
}

/// The pid `home`'s `daemon.lock` names, if it names one.
fn written_pid(home: &Path) -> Option<u32> {
    std::fs::read_to_string(home.join("daemon.lock")).ok()?.trim().parse().ok()
}
