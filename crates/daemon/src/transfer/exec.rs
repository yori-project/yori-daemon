//! `Exec`: a command checked, run in the current holder as a
//! terminal's program is (capped, and ended with everything it started),
//! its output passed on within its channel's credit, and ended when the
//! channel closes or after its timeout.

use crate::link::{ExecEvent, Link};
use crate::transfer::send_within;
use crate::{Conn, Credit, Daemon, TaskGuard, files, holder};
use anyhow::{Result, bail};
use bytes::Bytes;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;
use yori_proto::holder::ToHolder;
use yori_proto::{EXEC_TIMEOUT, ExecEnd, MAX_EXEC_ARGS, MAX_EXEC_INPUT, MAX_EXEC_TIMEOUT, ServerMsg};

impl Daemon {
    /// `Exec`: run a command in the current holder, capped
    /// and ended as a terminal's program is, on a channel of its own.
    #[allow(clippy::too_many_arguments)] // one per field of `Exec`
    pub(crate) async fn exec(
        &self,
        conn: &Conn,
        id: u64,
        argv: Vec<String>,
        cwd: Option<String>,
        mut env: Vec<(String, String)>,
        stdin: Option<Bytes>,
        timeout: Option<u32>,
    ) -> Result<()> {
        self.owner_only(conn, "run commands")?;
        self.not_handing_over()?;
        check_exec(&argv, &env, stdin.as_ref(), timeout)?;
        let timeout = Duration::from_secs(u64::from(timeout.unwrap_or(EXEC_TIMEOUT)));
        // Resolved and checked here, so the holder is given a folder that is one.
        let home = self.files_home();
        // Home when it names none: the daemon's, said explicitly, whatever
        // the environment the command is given says `HOME` is.
        let dir = cwd.unwrap_or_else(|| home.to_string_lossy().into_owned());
        let cwd = tokio::task::spawn_blocking(move || -> Result<String> {
            let dir = files::resolve(&dir, &home)?;
            let real =
                std::fs::canonicalize(&dir).map_err(|_| anyhow::anyhow!("there is no folder at {}", dir.display()))?;
            if !real.is_dir() {
                bail!("{} isn't a folder", real.display());
            }
            Ok(real.to_string_lossy().into_owned())
        })
        .await??;
        // Its own token, as a terminal's program has: everything it starts
        // carries it, and ends with it.
        let token = holder::sweep::new_token()?;
        env.retain(|(k, _)| k != holder::sweep::TOKEN_VAR);
        env.push((holder::sweep::TOKEN_VAR.into(), token.clone()));
        env.extend(crate::programs_folder::environment(self.config.home.as_deref()));
        // Before it starts: a command never runs without a channel to say how it went.
        conn.free_channel()?;
        let exec = ToHolder::Exec { id: 0, argv, cwd: Some(cwd), env, stdin: false };
        // A holder whose last terminal just ended is closing; then a new one starts.
        let (link, hid, started, events) = loop {
            let link = self.current_holder().await?;
            match link.exec(exec.clone(), stdin.clone()) {
                Ok((hid, started, events)) => break (link, hid, started, events),
                Err(_) if !link.is_open() => continue,
                Err(e) => return Err(e),
            }
        };
        let started = match started.await {
            Ok(Ok(begun)) => begun.started,
            failed => {
                // It never ran: nothing of it stays (a holder left with
                // nothing to run exits).
                link.drop_exec(hid);
                self.exec_ended(&link);
                match failed {
                    Ok(Err(reason)) => bail!("{reason}"),
                    _ => bail!("the holder stopped while starting the command"),
                }
            }
        };
        let credit = Credit::new();
        let (out, sending) = (conn.out.clone(), credit.clone());
        let ending = Ending { token, started, spare: link.hello.pid, log: self.config.log.clone() };
        // Until its task runs, dropping this ends it (nothing would say how it went).
        let kill = KillOnDrop { link: link.clone(), id: hid, ended: false };
        let task = move |channel| -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(run_exec(kill, events, sending, out, channel, timeout, ending))
        };
        self.open_transfer(conn, credit, None, ServerMsg::ExecStarted { id }, task).await.map(|_| ())
    }
}

/// An exec's request checked: a command, arguments and environment within
/// [`MAX_EXEC_ARGS`], input within [`MAX_EXEC_INPUT`], a timeout of 1 s to
/// [`MAX_EXEC_TIMEOUT`].
fn check_exec(argv: &[String], env: &[(String, String)], stdin: Option<&Bytes>, timeout: Option<u32>) -> Result<()> {
    if argv.is_empty() || argv[0].is_empty() {
        bail!("the command is empty");
    }
    let size: usize =
        argv.iter().map(|a| a.len() + 1).sum::<usize>() + env.iter().map(|(k, v)| k.len() + v.len() + 2).sum::<usize>();
    if size > MAX_EXEC_ARGS {
        bail!("the command and its environment are longer than {} KiB", MAX_EXEC_ARGS >> 10);
    }
    if argv.iter().any(|a| a.contains('\0')) {
        bail!("an argument can't hold a NUL byte");
    }
    for (k, v) in env {
        if k.is_empty() || k.contains('=') || k.contains('\0') || v.contains('\0') {
            bail!("{k:?} can't be set: a name has no `=` or NUL, and isn't empty");
        }
    }
    if stdin.is_some_and(|s| s.len() > MAX_EXEC_INPUT) {
        bail!("the input is bigger than {} MiB", MAX_EXEC_INPUT >> 20);
    }
    match timeout {
        Some(0) => bail!("a timeout is at least 1 second"),
        Some(t) if t > MAX_EXEC_TIMEOUT => bail!("a timeout is at most {} seconds (an hour)", MAX_EXEC_TIMEOUT),
        _ => Ok(()),
    }
}

/// What a daemon needs to end what an exec started if its holder stops
/// before it does.
struct Ending {
    token: String,
    started: yori_proto::holder::Started,
    /// The holder's pid, never signalled.
    spare: u32,
    log: crate::Log,
}

/// Asks the holder to end the exec when dropped (the channel closed, the
/// connection went, the daemon stopped), unless it has ended.
struct KillOnDrop {
    link: Arc<Link>,
    id: u64,
    ended: bool,
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if !self.ended {
            self.link.send(ToHolder::Kill { id: self.id });
        }
    }
}

/// Run exec `id` of `link` for `channel`: pass its output on within the
/// channel's credit, end it after `timeout`, and say how it ended. If the
/// holder stops first, end what it started here (its cgroup, its token and
/// its session), as for a terminal whose holder died.
async fn run_exec(
    mut kill: KillOnDrop,
    mut events: mpsc::UnboundedReceiver<ExecEvent>,
    credit: Arc<Credit>,
    out: mpsc::Sender<(u16, ServerMsg)>,
    channel: u16,
    timeout: Duration,
    ending: Ending,
) {
    let (link, id) = (kill.link.clone(), kill.id);
    let timed_out = Arc::new(AtomicBool::new(false));
    let _timer = {
        let (link, timed_out) = (link.clone(), timed_out.clone());
        TaskGuard::spawn(async move {
            tokio::time::sleep(timeout).await;
            timed_out.store(true, Ordering::SeqCst);
            link.send(ToHolder::Kill { id });
        })
    };
    loop {
        match events.recv().await {
            Some(ExecEvent::Output(stream, bytes)) => {
                if send_within(&credit, &out, channel, ServerMsg::ExecOutput { stream, bytes }).await.is_err() {
                    return;
                }
            }
            Some(ExecEvent::Ended { code, signal, stdout_cut, stderr_cut }) => {
                kill.ended = true;
                let timed_out = timed_out.load(Ordering::SeqCst);
                let end = ExecEnd { code, signal, timed_out, stdout_cut, stderr_cut };
                let _ = out.send((channel, ServerMsg::ExecEnded(end))).await;
                return;
            }
            None if link.was_released() => {
                // Handed over to the next daemon: the holder ended it as
                // this daemon's connection went.
                kill.ended = true;
                let message = "the daemon restarted; the command was ended".to_string();
                let _ = out.send((channel, ServerMsg::Failed { message, refusal: None })).await;
                return;
            }
            None => {
                kill.ended = true;
                let Ending { token, started, spare, log } = ending;
                let swept = tokio::task::spawn_blocking(move || {
                    if let Some(dir) = &started.cgroup
                        && let Err(why) = crate::platform::limits::kill_terminal_cgroup(dir)
                    {
                        crate::log::log!(log, "yori: an exec's cgroup wasn't killed: {why}");
                    }
                    let session = holder::sweep::Session { id: started.pid, started: started.started };
                    holder::sweep::end(Some(&token), Some(session), &[spare]);
                });
                let _ = swept.await;
                let message = "the holder running it stopped: it was ended, with everything it started".to_string();
                let _ = out.send((channel, ServerMsg::Failed { message, refusal: None })).await;
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests;
