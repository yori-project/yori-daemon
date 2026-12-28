//! `yori restart` and `yori holders`: moving the daemon onto another build
//! without ending terminals, and seeing which holders keep them running.
//!
//! A restart asks the running daemon to hand over (it decides whether this
//! build may take over), then starts this build's daemon,
//! which adopts the holders and restores the saved screens.
//!
//! The major is settled first, by the preamble. A daemon of this flow is
//! asked in major 1, saying everything this build speaks and reads (its
//! `Successor`), which that daemon checks; it refuses a hand-over said in
//! legacy. A daemon of 0.1.1 is asked in legacy: its `Status`, `Handover`
//! and `HandoverInPlace`, and their answers, encode as 0.1.1's do, the
//! successor in legacy's build info. A daemon older than 0.1.1 isn't
//! asked: it is left running, and told so with [`TOO_OLD_TO_HAND_OVER`].

mod holders;
mod restarted;

use crate::ls::count;
use crate::{Conn, Settled, home};
use anyhow::{Result, bail};
pub use holders::holders;
use restarted::{after_handover, in_place};
use std::time::Duration;
use tokio::net::UnixStream;
use yori_proto::{Build, BuildInfo, ClientMsg, DaemonStatus, LimitsStatus, PROTOCOL_VERSION, ServerMsg, Successor};

/// How long the new daemon may take to start listening.
const START_WAIT: Duration = Duration::from_secs(20);

/// The exit code when the running daemon is older than 0.1.1, too old to
/// hand over to this build at all. Not a refusal of this build:
/// `scripts/install.sh` installs anyway.
pub const TOO_OLD_TO_HAND_OVER: i32 = 3;

/// How `yori restart`'s summary of what happened begins. The lines after
/// it are the files the new daemon left as it is or set aside, so `yori
/// connect` says the summary and those, of a restart it runs on a server.
pub const RESTARTED_ONTO: &str = "restarted onto";

/// The capability of a daemon that restarts in place when its service
/// manager started it.
const IN_PLACE: &str = "in-place";

/// The running daemon, spoken to in its own protocol.
enum Running {
    /// A daemon of this flow, in major 1.
    One(Conn),
    /// A daemon of 0.1.1, in legacy.
    Legacy(Conn),
}

impl Running {
    /// `conn`, as the major it settled on.
    fn of(conn: Conn) -> Running {
        match conn.speech {
            crate::Speech::One => Running::One(conn),
            crate::Speech::Legacy => Running::Legacy(conn),
        }
    }

    /// The running daemon: in major 1 when it answers the preamble, else in
    /// legacy ([`Running::legacy`]).
    async fn connect(stream: UnixStream, me: &str) -> Result<Running> {
        match crate::settle_here(stream).await? {
            Settled::One(conn) => Ok(Running::One(*conn)),
            Settled::Legacy(stream) => Running::legacy(stream, me).await,
        }
    }

    /// A daemon that didn't answer the preamble: 0.1.1's, said hello to in
    /// legacy. One older than 0.1.1 refuses that hello, saying the older
    /// version it speaks: then this exits with [`TOO_OLD_TO_HAND_OVER`]
    /// and says what to do.
    async fn legacy(stream: UnixStream, me: &str) -> Result<Running> {
        let e = match crate::hello_in_legacy(stream).await {
            Ok(conn) => return Ok(Running::Legacy(conn)),
            Err(e) => e,
        };
        match crate::speaks(&e) {
            Some(v) if v < PROTOCOL_VERSION => {
                eprintln!("{}", too_old_to_hand_over(&e, me));
                std::process::exit(TOO_OLD_TO_HAND_OVER);
            }
            _ => Err(e),
        }
    }

    /// `Status`, and the limits with it.
    async fn status(&mut self) -> Result<(DaemonStatus, LimitsStatus)> {
        let (Running::One(conn) | Running::Legacy(conn)) = self;
        match conn.request(|id| ClientMsg::Status { id }).await? {
            ServerMsg::Status { status, limits, .. } => Ok((status, limits)),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// Ask it to hand over to this build, `me`: how many terminals it
    /// hands over. `force` is said, as ever, though a daemon of this flow
    /// yields nothing to it.
    async fn hand_over(&mut self, me: &BuildInfo, force: bool, check: bool) -> Result<u32> {
        match self {
            Running::One(conn) => {
                let successor = successor(me);
                handed(conn.request(|id| ClientMsg::Handover { id, successor, force, check }).await?)
            }
            Running::Legacy(conn) => {
                let successor = me.clone();
                handed(conn.request(|id| ClientMsg::LegacyHandover { id, successor, force, check }).await?)
            }
        }
    }

    /// Ask it to restart in place onto `me`, when it says it can: its
    /// answer. None when it can't, so it is asked to hand over instead.
    async fn hand_over_in_place(&mut self, me: &BuildInfo, force: bool) -> Result<Option<ServerMsg>> {
        Ok(Some(match self {
            Running::One(conn) if restarts_in_place(conn) => {
                let successor = successor(me);
                conn.request(|id| ClientMsg::HandoverInPlace { id, successor, force }).await?
            }
            Running::Legacy(conn) if restarts_in_place(conn) => {
                let successor = me.clone();
                conn.request(|id| ClientMsg::LegacyHandoverInPlace { id, successor, force }).await?
            }
            _ => return Ok(None),
        }))
    }
}

/// Whether the daemon on `conn` says it restarts in place.
fn restarts_in_place(conn: &Conn) -> bool {
    conn.capabilities.iter().any(|c| c == IN_PLACE)
}

/// How many terminals a hand-over answered `reply` hands over.
fn handed(reply: ServerMsg) -> Result<u32> {
    match reply {
        ServerMsg::HandoverOk { terminals, .. } => Ok(terminals),
        other => bail!("unexpected reply {other:?}"),
    }
}

/// This build, `me`, as a hand-over's successor in major 1: everything it
/// speaks and reads, the chat folder's files, which only clients open,
/// among them.
fn successor(me: &BuildInfo) -> Successor {
    let release = yori_daemon::version::release_of(&me.version);
    yori_daemon::this_build_as_successor(release, &me.build, &yori_client::session_chat::file_kinds())
}

pub async fn run(force: bool, check: bool) -> Result<()> {
    let me = home::build_async().await?;
    let Some(stream) = home::existing_daemon().await else {
        if !check {
            println!("no daemon running; the next yori command starts {me}");
        }
        return Ok(());
    };
    let mut running = Running::connect(stream, &me.to_string()).await?;
    let (status, _) = running.status().await?;
    // A daemon that can restart in place decides whether it does (its
    // service manager started it), or hands over as before.
    if !check && let Some(reply) = running.hand_over_in_place(&me, force).await? {
        return in_place_answered(reply, running, &me, &status).await;
    }
    hand_over(running, &me, &status, force, check).await
}

/// Whether a daemon runs, of another build than this one.
pub async fn daemon_runs_another_build() -> Result<bool> {
    let me = home::build_async().await?;
    let Some(stream) = home::existing_daemon().await else { return Ok(false) };
    let (status, _) = Running::connect(stream, &me.to_string()).await?.status().await?;
    Ok(status.build.build != me.build)
}

/// What the running daemon answered when asked to restart in place: it
/// does, or it hands over as before.
async fn in_place_answered(reply: ServerMsg, running: Running, me: &BuildInfo, status: &DaemonStatus) -> Result<()> {
    match reply {
        ServerMsg::HandingOverInPlace { terminals, .. } => {
            println!("handing {} over to {me} in place", count(terminals as usize, "terminal"));
            drop(running);
            in_place(me, status).await
        }
        ServerMsg::HandoverOk { terminals, .. } => after_handover(me, terminals, running).await,
        other => bail!("unexpected reply {other:?}"),
    }
}

/// Ask the running daemon to hand over to this build (with `check`, only
/// whether it would), and say what happened.
async fn hand_over(
    mut running: Running,
    me: &BuildInfo,
    status: &DaemonStatus,
    force: bool,
    check: bool,
) -> Result<()> {
    let terminals = running.hand_over(me, force, check).await?;
    if check {
        println!("{}", can_hand_over(&status.build, terminals, me));
        return Ok(());
    }
    after_handover(me, terminals, running).await
}

/// What `yori restart --check` says when the running daemon `running`
/// can hand `terminals` over to `me`.
fn can_hand_over(running: &Build, terminals: u32, me: &BuildInfo) -> String {
    format!("the running daemon ({running}) can hand {} over to {me}", count(terminals as usize, "terminal"))
}

/// What `yori restart` and `yori holders` say, exiting with
/// [`TOO_OLD_TO_HAND_OVER`], when the running daemon is older than 0.1.1
/// (`e`, its refusal of this build's hello) and can't hand over to `me`.
fn too_old_to_hand_over(e: &anyhow::Error, me: &str) -> String {
    format!(
        "yori: the running daemon is older than 0.1.1 ({e:#}): it can't hand its terminals over to this build or \
         list its holders. Stop it (its terminals end with it), and the next yori command starts {me}"
    )
}

#[cfg(test)]
mod tests;
