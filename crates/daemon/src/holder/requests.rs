//! Each message a daemon sends a holder: starts, input, sizes, watches,
//! nudges, execs and ends.

use super::output::{Tell, Watching, pump};
use super::{Descendants, Held, Holder, NUDGE_PAUSE, exec, size_ok, spawn, spawned_reply, sweep};
use crate::TaskGuard;
use anyhow::{Context as _, Result};
use portable_pty::PtySize;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::mpsc;
use yori_proto::holder::{self as hp, FromHolder, ToHolder};
use yori_vt::{MAX_COLS, MAX_ROWS};

impl Holder {
    pub(super) async fn handle(
        self: &Arc<Self>,
        msg: ToHolder,
        conn: u64,
        out: &mpsc::Sender<FromHolder>,
        pumps: &mut BTreeMap<u64, TaskGuard>,
        first: &mut BTreeMap<u64, Watching>,
        revision: u32,
    ) -> Result<()> {
        // What this daemon reads: `Limits` and `Started` (3), `Wrote` (6),
        // `Program` (7, told by its pumps), `StartedIn` (9).
        let limits = revision >= 3;
        match msg {
            ToHolder::Spawn { id, name, command, argv, cwd, env, cols, rows } => {
                let reply = if !size_ok(cols, rows) {
                    FromHolder::SpawnFailed {
                        id,
                        reason: format!("{cols}x{rows} is outside 1x1 to {MAX_COLS}x{MAX_ROWS}"),
                    }
                } else if self.terminals.lock().unwrap().contains_key(&id) || self.exec(id).is_some() {
                    FromHolder::SpawnFailed { id, reason: format!("terminal {id} already exists") }
                } else {
                    let ending = Descendants { token: sweep::token_in(&env), spare: self.daemons.clone() };
                    let holder = self.clone();
                    let spawn = move || {
                        let program = spawn::Program { argv, cwd, env };
                        Held::spawn(id, name, command, program, cols, rows, ending, &holder)
                    };
                    match tokio::task::spawn_blocking(spawn).await.context("starting the program")? {
                        Ok(held) => {
                            let pid = held.pid;
                            if let (Some(watch), Some(cgroup)) = (&self.capping.watch, &held.cgroup) {
                                watch.watch(id, cgroup);
                            }
                            let started = hp::Started {
                                id,
                                pid,
                                started: sweep::Session::of_program(pid).started,
                                cgroup: held.cgroup.as_ref().map(|c| c.dir().to_string_lossy().into_owned()),
                            };
                            first.insert(id, Watching::spawned(&held));
                            let folder = held.started_in.clone();
                            self.terminals.lock().unwrap().insert(id, held);
                            spawned_reply(revision, started, folder)
                        }
                        Err(e) => FromHolder::SpawnFailed { id, reason: format!("{e:#}") },
                    }
                };
                let spawned =
                    matches!(reply, FromHolder::Spawned { .. } | FromHolder::Started(_) | FromHolder::StartedIn { .. });
                out.send(reply).await?;
                if spawned && limits {
                    out.send(FromHolder::Limits(self.limits())).await?;
                }
            }
            ToHolder::Input { id, bytes } => {
                if let Some(t) = self.get(id) {
                    let _ = t.input.send(Some(bytes));
                } else if let Some(e) = self.exec(id) {
                    e.input(bytes);
                }
            }
            ToHolder::Resize { id, cols, rows } => {
                if let Some(t) = self.get(id).filter(|_| size_ok(cols, rows)) {
                    let size = PtySize { cols, rows, pixel_width: 0, pixel_height: 0 };
                    let resized = t.master.lock().unwrap().as_ref().is_some_and(|m| m.resize(size).is_ok());
                    if resized {
                        *t.size.lock().unwrap() = (cols, rows);
                    }
                }
            }
            ToHolder::Kill { id } => {
                if let Some(t) = self.get(id) {
                    let mut ending = t.ending.lock().unwrap();
                    if ending.is_none() {
                        let grace = *self.kill_grace.lock().unwrap();
                        *ending = Some(TaskGuard::spawn(end(t.clone(), grace)));
                    }
                } else if let Some(e) = self.exec(id) {
                    e.kill();
                }
            }
            ToHolder::Watch { id, from } => {
                if let Some(t) = self.get(id) {
                    let first = first.remove(&id);
                    // Counted from this message on: what this connection
                    // sends after its `Watch` is told, every byte of it.
                    let wrote = (revision >= 6).then(|| t.written.load(Ordering::Acquire));
                    let tell = Tell { wrote, programs: revision >= 7, folders: revision >= 8 };
                    pumps.insert(id, TaskGuard::spawn(pump(t, from, out.clone(), first, tell)));
                }
            }
            ToHolder::Forget { id } => {
                pumps.remove(&id);
                first.remove(&id);
                let removed = self.terminals.lock().unwrap().remove(&id);
                if let Some(t) = removed {
                    // Normally it has ended already; if not, it ends now.
                    t.signal(libc::SIGHUP);
                }
                if self.is_empty() {
                    self.finished.send_replace(true);
                }
            }
            ToHolder::Retire => {
                if self.is_empty() {
                    self.finished.send_replace(true);
                }
            }
            ToHolder::Nudge { id } => {
                // Not tied to this connection: it finishes even if the
                // daemon goes away meanwhile.
                if let Some(t) = self.get(id) {
                    let hold = self.nudge_hold.lock().unwrap().clone();
                    tokio::spawn(nudge(t, hold));
                }
            }
            ToHolder::Release { id } => {
                // The daemon won't watch it: it runs on now. A pump (a
                // `Watch` already sent) keeps its own flow control.
                first.remove(&id);
            }
            ToHolder::Exec { id, argv, cwd, env, stdin } => {
                let reply = if self.terminals.lock().unwrap().contains_key(&id) || self.exec(id).is_some() {
                    FromHolder::SpawnFailed { id, reason: format!("terminal or exec {id} already exists") }
                } else {
                    let descendants = Descendants { token: sweep::token_in(&env), spare: self.daemons.clone() };
                    let (holder, out) = (self.clone(), out.clone());
                    let spawn = move || {
                        let program = spawn::ExecProgram { argv, cwd, env };
                        exec::spawn(id, conn, program, stdin, descendants, &holder, out)
                    };
                    match tokio::task::spawn_blocking(spawn).await.context("starting the command")? {
                        Ok((_, started)) => FromHolder::Started(started),
                        Err(e) => FromHolder::SpawnFailed { id, reason: format!("{e:#}") },
                    }
                };
                out.send(reply).await?;
            }
            ToHolder::EndInput { id } => {
                if let Some(e) = self.exec(id) {
                    e.end_input();
                }
            }
        }
        Ok(())
    }
}

/// Resize `t`'s PTY one row smaller and, after [`NUDGE_PAUSE`], back to
/// its size then (the last a daemon asked for, which a `Resize` meanwhile
/// changes), so its program draws itself again. Not for one row. `hold`:
/// tests only ([`Holder::hold_nudges`]).
async fn nudge(t: Arc<Held>, hold: Option<Arc<tokio::sync::Semaphore>>) {
    let (cols, rows) = *t.size.lock().unwrap();
    if rows <= 1 {
        return;
    }
    let pty_size = |cols, rows| PtySize { cols, rows, pixel_width: 0, pixel_height: 0 };
    let resize = |cols, rows| t.master.lock().unwrap().as_ref().is_some_and(|m| m.resize(pty_size(cols, rows)).is_ok());
    if !resize(cols, rows - 1) {
        return;
    }
    tokio::time::sleep(NUDGE_PAUSE).await;
    if let Some(gate) = hold
        && let Ok(permit) = gate.acquire().await
    {
        permit.forget();
    }
    let (cols, rows) = *t.size.lock().unwrap();
    resize(cols, rows);
}

/// End `t`'s program: hangup, then (if it is still running after `grace`,
/// [`kill_grace`] but in tests) SIGTERM to its process group, then SIGKILL.
/// Waits for the exit itself, never for a fixed time once it has exited.
/// Once it has exited, everything it started is swept as after any exit
/// ([`sweep`]).
async fn end(t: Arc<Held>, grace: Duration) {
    let mut changed = t.changed.subscribe();
    let reaped = |t: &Held| t.out.lock().unwrap().reaped.is_some();
    for signal in [libc::SIGHUP, libc::SIGTERM, libc::SIGKILL] {
        if !t.signal(signal) {
            return; // it has ended
        }
        if signal != libc::SIGKILL {
            let _ = tokio::time::timeout(grace, changed.wait_for(|_| reaped(&t))).await;
        }
    }
}
