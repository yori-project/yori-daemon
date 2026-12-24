//! Each message a daemon sends a holder: starts, input, sizes, watches,
//! nudges, execs and ends.

use super::output::{Watching, pump};
use super::{Descendants, Held, Holder, NUDGE_PAUSE, exec, size_ok, spawn, sweep};
mod starting;
use crate::{TaskGuard, log};
use anyhow::{Context as _, Result};
use portable_pty::PtySize;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::mpsc;
use yori_proto::holder::{FromHolder, ToHolder};

impl Holder {
    pub(super) async fn handle(
        self: &Arc<Self>,
        msg: ToHolder,
        conn: u64,
        out: &mpsc::Sender<FromHolder>,
        pumps: &mut BTreeMap<u64, TaskGuard>,
        first: &Arc<std::sync::Mutex<BTreeMap<u64, Watching>>>,
    ) -> Result<()> {
        match msg {
            ToHolder::Spawn { id, name, command, argv, cwd, env, cols, rows } => {
                let program = spawn::Program { argv, cwd, env, checks: None };
                let launch = spawn::Launch { id, name, command, program, size: (cols, rows) };
                self.start_requested(launch, out, first, conn).await?;
            }
            ToHolder::SpawnChecked { spawn, checks } => {
                let program = spawn::Program {
                    argv: Some(spawn.argv),
                    cwd: Some(spawn.cwd),
                    env: spawn.env,
                    checks: Some(*checks),
                };
                let launch = spawn::Launch {
                    id: spawn.id,
                    name: spawn.name,
                    command: spawn.command,
                    program,
                    size: (spawn.cols, spawn.rows),
                };
                self.start_checked_background(launch, conn, out.clone(), first.clone()).await?;
            }
            ToHolder::CheckedPaste(paste) => {
                let request = paste.request;
                let accepted = self
                    .get(paste.terminal)
                    .ok_or(yori_proto::agent_handover::Refusal::TargetUnavailable)
                    .and_then(|terminal| terminal.checked_input(conn, paste, out.clone()));
                if let Err(reason) = accepted {
                    out.send(FromHolder::CheckedPasted {
                        request,
                        result: yori_proto::holder::checked::PasteResult::Refused(reason),
                    })
                    .await?;
                }
            }
            ToHolder::CancelCheckedPaste { request, caller } => {
                for terminal in self.terminals.lock().unwrap().values() {
                    terminal.admission.lock().unwrap().cancel(request, caller);
                }
            }
            ToHolder::Input { id, bytes } => self.handle_input(id, bytes),
            ToHolder::Resize { id, cols, rows } => {
                if let Some(t) = self.get(id).filter(|_| size_ok(cols, rows)) {
                    let size = PtySize { cols, rows, pixel_width: 0, pixel_height: 0 };
                    let resized = t.master.lock().unwrap().as_ref().is_some_and(|m| m.resize(size).is_ok());
                    if resized {
                        *t.size.lock().unwrap() = (cols, rows);
                    }
                }
            }
            ToHolder::Kill { id } => self.kill_requested(id),
            ToHolder::Watch { id, from } => {
                if let Some(t) = self.get(id) {
                    let first = first.lock().unwrap().remove(&id);
                    // Counted from this message on: what this connection
                    // sends after its `Watch` is told, every byte of it.
                    let written = t.written.load(Ordering::Acquire);
                    pumps.insert(id, TaskGuard::spawn(pump(t, from, out.clone(), first, written)));
                }
            }
            ToHolder::Forget { id } => self.forget_requested(id, pumps, first),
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
                first.lock().unwrap().remove(&id);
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
                        Ok((_, started)) => FromHolder::Started { started, folder: None },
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

    fn handle_input(&self, id: u64, bytes: Vec<u8>) {
        if let Some(t) = self.get(id) {
            if t.ordinary_input(bytes) == super::agent_handover::OrdinaryInput::BlockedByChecked {
                log!(self.log, "yori holder: dropped ordinary input for terminal {id} during active checked paste");
            }
        } else if let Some(e) = self.exec(id) {
            e.input(bytes);
        }
    }
}

fn remove_terminal(holder: &Holder, id: u64) -> Option<Arc<Held>> {
    let mut terminals = holder.terminals.lock().unwrap();
    terminals.get(&id)?.admission.lock().unwrap().revoke();
    terminals.remove(&id)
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
