//! Stopping a machine at the end of a run: its terminals ended, its daemon and
//! holders stopped, no daemon the harness didn't start left, and killing it at
//! once when the run is dropped.

use super::builds::remove_builds;
use super::{Kind, Machine, Running};
use crate::client::{self, Reply};
use crate::holders;
use crate::wait::{CHECK_TIMEOUT, PROCESS_TIMEOUT};
use crate::watchdog::Watchdog;
use anyhow::{Result, bail};
use std::process::ExitStatus;
use std::time::Duration;
use yori_proto::{ClientMsg, Role};

impl Machine {
    /// End every terminal still running, then stop the daemon and its
    /// holders. Only ever stops what this harness started.
    pub(crate) async fn stop(&self) -> Result<()> {
        let loopback_only = self.listened_only_on_loopback().await;
        let real = self.holders_are_processes();
        let before = if real { holders::find(&self.0.home).await } else { Vec::new() };
        let ended = self.end_terminals().await.and(loopback_only);
        match &self.0.kind {
            Kind::Process(p) => {
                // Holders exit by themselves once their last terminal is
                // forgotten, which the daemon has to be there to say: with
                // its daemon gone for good (crashed and not started again,
                // so its terminals weren't ended), a holder with terminals
                // never exits, and is stopped at once.
                let gone = p.running.lock().unwrap().is_none();
                let patience = if gone { Duration::ZERO } else { PROCESS_TIMEOUT };
                let mut pids = before;
                pids.extend(holders::find(&self.0.home).await);
                pids.sort();
                pids.dedup();
                holders::stop(&self.0.home, pids, patience, PROCESS_TIMEOUT).await;
                let taken = p.running.lock().unwrap().take();
                if let Some(running) = taken {
                    stop_daemon(running, &p.watchdog).await;
                }
                // Any holder a crashed daemon left with no terminals.
                let left = holders::find(&self.0.home).await;
                holders::stop(&self.0.home, left, PROCESS_TIMEOUT, PROCESS_TIMEOUT).await;
                if let Some(slice) = &p.slice {
                    slice.remove();
                }
                let builds = p.builds_dir.clone();
                let _ = tokio::task::spawn_blocking(move || remove_builds(&builds)).await;
            }
            Kind::Added(added) => added.stop(before).await,
        }
        // A stray daemon is the worse news, so it's the error reported.
        self.no_stray_daemon().await.and(ended)
    }

    /// Once its daemon has stopped, nothing may answer on the machine's
    /// socket. If something does, a `yori` started a daemon of its own
    /// (its daemon wasn't answering when a CLI person ran it). The harness
    /// didn't start that one, so it never signals it: it fails the run and
    /// says which process it is.
    pub(super) async fn no_stray_daemon(&self) -> Result<()> {
        let Ok(stream) = tokio::net::UnixStream::connect(self.socket()).await else { return Ok(()) };
        let pid = stream.peer_cred().ok().and_then(|c| c.pid());
        // An in-process machine's own socket: closed here, but a child
        // forked meanwhile (another run starting a process) holds a copy
        // until it execs.
        if pid.is_some_and(|p| u32::try_from(p).ok() == Some(std::process::id())) {
            return Ok(());
        }
        let who = match pid {
            Some(pid) => format!("pid {pid}"),
            None => "its pid is unknown".to_string(),
        };
        bail!(
            "a daemon the harness didn't start is running on {} ({who}, listening on {}); it was left running",
            self.0.name,
            self.socket().display()
        )
    }

    /// End every terminal over the protocol, each from its own connection
    /// attached to it, and wait to be told each one ended: the daemon says
    /// so only once the program has exited and been reaped.
    async fn end_terminals(&self) -> Result<()> {
        if matches!(&self.0.kind, Kind::Process(p) if p.running.lock().unwrap().is_none()) {
            return Ok(()); // crashed and not started again: holders are stopped directly
        }
        let harness = self.connect("harness", Role::Owner).await?;
        let subscribe = |id| ClientMsg::Subscribe { id, session: None, after: None };
        let names = match harness.request(subscribe, CHECK_TIMEOUT).await? {
            Some(Reply::Snapshot(list)) => client::names(&list),
            _ => bail!(
                "{} didn't answer a request for its list of terminals within {}",
                self.0.name,
                client::secs(CHECK_TIMEOUT)
            ),
        };
        harness.close();
        let ended = futures_util::future::join_all(names.into_iter().map(|n| self.end_terminal(n))).await;
        ended.into_iter().collect()
    }

    async fn end_terminal(&self, name: String) -> Result<()> {
        let c = self.connect("harness", Role::Owner).await?;
        let attach = |id| ClientMsg::Attach { id, terminal: name.clone(), cols: client::COLS, rows: client::ROWS };
        // Known from here on by the address the daemon gave it: its name,
        // if it was given one (a helper's, `yori run --name`).
        let name = match c.request(attach, CHECK_TIMEOUT).await? {
            Some(Reply::Attached(address)) => address,
            // It ended by itself since the list was made.
            Some(Reply::Error(_)) => return Ok(()),
            _ => bail!("couldn't attach to {name} on {} to end it", self.0.name),
        };
        let mark = c.mark();
        c.send_request(|id| ClientMsg::Kill { id, terminal: name.clone() })?;
        // Told it ended (or was lost); or the kill was refused because the
        // program had already gone (it ended just as we attached).
        let done = c
            .wait_for(CHECK_TIMEOUT, |v| {
                let ended = v.terminal(&name).is_some_and(|t| t.ended.is_some());
                (ended || v.errors_since(mark).next().is_some()).then_some(())
            })
            .await;
        c.close();
        match done {
            Some(()) => Ok(()),
            None => bail!("{name} on {} didn't end within {} of being ended", self.0.name, client::secs(CHECK_TIMEOUT)),
        }
    }

    /// Stop the daemon and holders now, from a destructor: no waiting.
    /// Never panics on a lock a panicking thread left poisoned: it runs from
    /// destructors.
    pub(crate) fn kill_now(&self) {
        match &self.0.kind {
            Kind::Process(p) => {
                if let Some(mut running) = p.running.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
                    if running.is_ours() {
                        kill_group(running.pid);
                    }
                    p.watchdog.release(running.pid);
                    if let Some(child) = &mut running.child {
                        let _ = child.start_kill();
                    }
                    for task in running.logging {
                        task.abort();
                    }
                }
                holders::kill_now(&self.0.home);
                if let Some(slice) = &p.slice {
                    slice.remove();
                }
                remove_builds(&p.builds_dir);
            }
            Kind::Added(added) => added.kill_now(),
        }
    }
}

/// SIGKILL a process group this harness started (its id is the daemon's pid).
pub(super) fn kill_group(pgid: u32) {
    if let Ok(pgid) = libc::pid_t::try_from(pgid) {
        // SAFETY: kill has no memory effects; the group is one we created.
        unsafe {
            libc::kill(-pgid, libc::SIGKILL);
        }
    }
}

/// Kill a daemon this harness started and wait for it to be gone.
pub(super) async fn stop_daemon(running: Running, watchdog: &Watchdog) {
    if running.is_ours() {
        kill_group(running.pid);
    }
    watchdog.release(running.pid);
    wait_daemon(running, PROCESS_TIMEOUT).await;
}

/// Wait for a daemon to exit (and its log to be copied). False if it was
/// still running after `within`.
pub(super) async fn wait_daemon(running: Running, within: Duration) -> bool {
    !matches!(waited_for(running, within).await, Waited::StillRunning)
}

/// How a daemon the harness waited for ended.
pub(super) enum Waited {
    /// It exited: how, for the harness's own child whose status could be
    /// read.
    Exited(Option<ExitStatus>),
    /// Still running after the wait (the harness's own child is then
    /// killed, as it is dropped).
    StillRunning,
}

/// Wait for a daemon to exit, at most `within`, and its log to be copied.
pub(super) async fn waited_for(running: Running, within: Duration) -> Waited {
    let Running { pid, child, logging, .. } = running;
    let waited = match child {
        Some(mut child) => match tokio::time::timeout(within, child.wait()).await {
            Ok(status) => Waited::Exited(status.ok()),
            Err(_) => Waited::StillRunning,
        },
        None if holders::exits_within(pid, within).await => Waited::Exited(None),
        None => Waited::StillRunning,
    };
    for task in logging {
        let _ = task.await;
    }
    waited
}
