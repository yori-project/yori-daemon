//! `yori restart` and `yori holders`: moving the daemon onto another build
//! without ending terminals, and seeing which holders keep them running.
//!
//! A restart asks the running daemon to hand over (it decides whether this
//! build may take over), then starts this build's daemon,
//! which adopts the holders and restores the saved screens.
//!
//! A daemon of an older build (M2's, which speaks versions 1 to 3) is asked
//! through the version 2 bridge ([`yori_proto::bridge`]): `Status` and
//! `Handover` only, enough to move it onto this build, which reads its
//! state and adopts its holders. One of a later build, from
//! version 8 (`proto::OLDEST_RESTARTABLE`) up to this one's, is said hello
//! to in the version it speaks: its `Status`, `Handover` and
//! `HandoverInPlace`, and their answers, encode as this version's do. So is a
//! daemon that carries on after failing to restart in place, as the older build
//! it was.

mod holders;

use crate::ls::count;
use crate::{Conn, home};
use anyhow::{Context as _, Result, bail};
pub use holders::holders;
use std::time::Duration;
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use yori_proto::bridge::{self, Answer, Request};
use yori_proto::{self as proto, Build, BuildInfo, ClientMsg, DaemonStatus, LimitsStatus, ServerMsg};

/// How long the new daemon may take to start listening.
const START_WAIT: Duration = Duration::from_secs(20);

/// The exit code when the running daemon is too old to hand over at all
/// (it predates holders, protocol 1). Not a refusal of this build:
/// `scripts/install.sh` installs anyway.
pub const TOO_OLD_TO_HAND_OVER: i32 = 3;

/// The running daemon, spoken to in its own protocol.
enum Running {
    /// This build's protocol, version 11, or an earlier build's from
    /// [`proto::OLDEST_RESTARTABLE`] on (8 to 10), whose restart requests
    /// and answers are encoded alike.
    Current(Conn),
    /// An older build's, through the version 2 bridge.
    Older(Older),
}

/// A connection to an older build's daemon, in protocol version 2.
struct Older {
    rd: proto::Reader<OwnedReadHalf>,
    wr: proto::Writer<OwnedWriteHalf>,
}

impl Older {
    /// Say hello with version 2, which every daemon since holders serves.
    async fn hello(stream: UnixStream) -> Result<Older> {
        let (r, w) = stream.into_split();
        let mut older = Older { rd: proto::reader(r), wr: proto::writer(w) };
        let hello = proto::Hello { version: bridge::VERSION, name: crate::user_name() };
        proto::send_hello(&mut older.wr, &hello).await?;
        let greeting = tokio::time::timeout(crate::HELLO_WAIT, older.next())
            .await
            .map_err(|_| anyhow::anyhow!("the daemon didn't answer within {} s", crate::HELLO_WAIT.as_secs()))?;
        match greeting? {
            Answer::Welcome { .. } => Ok(older),
            other => bail!("unexpected greeting {other:?}"),
        }
    }

    /// The next answer it sends; its errors as an `Err`.
    async fn next(&mut self) -> Result<Answer> {
        let frame = proto::recv_frame(&mut self.rd).await?.context("the daemon closed the connection")?;
        match bridge::decode(&frame)? {
            Answer::Error(e) => bail!(e),
            answer => Ok(answer),
        }
    }

    async fn ask(&mut self, request: Request) -> Result<Answer> {
        proto::send_frame(&mut self.wr, bridge::encode(&request)?.into()).await?;
        loop {
            match self.next().await? {
                Answer::Other(_) => {}
                answer => return Ok(answer),
            }
        }
    }
}

/// The daemon again, on a new connection.
async fn again() -> Result<UnixStream> {
    home::existing_daemon().await.context("the daemon went away")
}

/// Say hello on `stream` in this build's version; to a daemon that refuses
/// it speaking a version `yori restart` asks in its own words
/// ([`proto::restartable`]: from [`proto::OLDEST_RESTARTABLE`] up to this
/// build's), again on a new connection (`reconnect`), in that version. Any
/// other refusal is the `Err` [`crate::speaks`] reads.
async fn hello_restartable(stream: UnixStream, reconnect: impl AsyncFnOnce() -> Result<UnixStream>) -> Result<Conn> {
    let e = match crate::hello(stream).await {
        Ok(conn) => return Ok(conn),
        Err(e) => e,
    };
    match crate::speaks(&e) {
        Some(v) if proto::restartable(v) => crate::hello_with(reconnect().await?, v).await,
        _ => Err(e),
    }
}

impl Running {
    /// The running daemon: this build's protocol, else an older build's
    /// through the bridge. A daemon from before holders (protocol 1) can't
    /// do either: then this exits with [`TOO_OLD_TO_HAND_OVER`] and says why.
    async fn connect(stream: UnixStream, me: &str) -> Result<Running> {
        let e = match hello_restartable(stream, again).await {
            Ok(conn) => return Ok(Running::Current(conn)),
            Err(e) => e,
        };
        match crate::speaks(&e) {
            Some(v) if (bridge::VERSION..proto::OLDEST_RESTARTABLE).contains(&v) => {
                let again = home::existing_daemon().await.context("the daemon went away")?;
                Ok(Running::Older(Older::hello(again).await?))
            }
            Some(_) => {
                eprintln!("{}", too_old_to_hand_over(&e, me));
                std::process::exit(TOO_OLD_TO_HAND_OVER);
            }
            None => Err(e),
        }
    }

    /// `Status`, and the limits with it (an older build's daemon doesn't
    /// say them over the bridge).
    async fn status(&mut self) -> Result<(DaemonStatus, Option<LimitsStatus>)> {
        match self {
            Running::Current(conn) => match conn.request(|id| ClientMsg::Status { id }).await? {
                ServerMsg::Status { status, limits, .. } => Ok((status, Some(limits))),
                other => bail!("unexpected reply {other:?}"),
            },
            Running::Older(older) => match older.ask(Request::Status).await? {
                Answer::Status(s) => Ok((s, None)),
                other => bail!("unexpected reply {other:?}"),
            },
        }
    }

    /// Ask it to hand over to `successor`: how many terminals it hands over.
    async fn hand_over(&mut self, successor: BuildInfo, force: bool, check: bool) -> Result<u32> {
        match self {
            Running::Current(conn) => {
                match conn.request(|id| ClientMsg::Handover { id, successor, force, check }).await? {
                    ServerMsg::HandoverOk { terminals, .. } => Ok(terminals),
                    other => bail!("unexpected reply {other:?}"),
                }
            }
            Running::Older(older) => match older.ask(Request::Handover { successor, force, check }).await? {
                Answer::HandoverOk { terminals } => Ok(terminals),
                other => bail!("unexpected reply {other:?}"),
            },
        }
    }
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
    if !check
        && let Running::Current(conn) = &mut running
        && conn.capabilities.iter().any(|c| c == "in-place")
    {
        let successor = me.clone();
        let reply = conn.request(|id| ClientMsg::HandoverInPlace { id, successor, force }).await?;
        return in_place_answered(reply, running, &me, &status).await;
    }
    hand_over(running, &me, &status, force, check).await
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
    let terminals = running.hand_over(me.clone(), force, check).await?;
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

/// What `yori restart` says, exiting with [`TOO_OLD_TO_HAND_OVER`], when
/// the running daemon is from before holders (`e`, its refusal of this
/// build's hello) and can't hand over to `me`.
fn too_old_to_hand_over(e: &anyhow::Error, me: &str) -> String {
    format!(
        "yori: the running daemon is from before holders ({e:#}): it can't hand its terminals over or list \
         holders. It keeps running until it stops, and the next yori command after that starts {me}"
    )
}

/// The running daemon has handed `terminals` over and exits once
/// `running` closes: start this build's daemon, and say what happened.
async fn after_handover(me: &BuildInfo, terminals: u32, running: Running) -> Result<()> {
    // From here until the new daemon is up, no daemon is watching: what this
    // prints (inside a Yori terminal) is kept by the holder and replayed.
    println!("handing {} over to {me}", count(terminals as usize, "terminal"));
    // The old daemon exits once this connection closes; the new one waits
    // for it to let go of the home's lock.
    drop(running);
    let started = home::start_daemon(true)?;
    let mut conn = crate::hello(home::wait_for_started(started, START_WAIT).await?).await?;
    let now = match conn.request(|id| ClientMsg::Status { id }).await? {
        ServerMsg::Status { status, .. } => status,
        other => bail!("unexpected reply {other:?}"),
    };
    if now.build.build != me.build {
        bail!("a daemon is running, but it is {} rather than {me}", now.build);
    }
    println!("{}", summary(me, &now, false));
    Ok(())
}

/// The running daemon (`before`) replaces itself with this build in its
/// own process: wait for it on the same
/// socket (where this waits in the backlog meanwhile), and say what
/// happened. If its exec failed, it carries on as the build it was.
async fn in_place(me: &BuildInfo, before: &DaemonStatus) -> Result<()> {
    let now = restarted_status(me).await?;
    if now.build.build == me.build && now.pid == before.pid {
        println!("{}", summary(me, &now, true));
        return Ok(());
    }
    if now.build.build == before.build.build && now.pid == before.pid {
        bail!(
            "the daemon couldn't restart in place onto {me} (its log says why), so it carries on as {}, with every terminal",
            now.build
        );
    }
    bail!(
        "a daemon is running, but it is {} (pid {}) rather than {me} in place (pid {})",
        now.build,
        now.pid,
        before.pid
    )
}

/// The status of the daemon restarting in place onto `me`, once it
/// answers, waiting as long as a hello may take.
async fn restarted_status(me: &BuildInfo) -> Result<DaemonStatus> {
    let asked = async {
        // If its exec failed it carries on as the build it was, which may
        // speak an older version: asked in that one.
        let mut conn = hello_restartable(home::wait_for_daemon(START_WAIT).await?, again).await?;
        match conn.request(|id| ClientMsg::Status { id }).await? {
            ServerMsg::Status { status, .. } => Ok(status),
            other => bail!("unexpected reply {other:?}"),
        }
    };
    // As long as a hello may take: the new image hashes its binary and
    // adopts every holder before it answers.
    let now = match tokio::time::timeout(crate::HELLO_WAIT, asked).await {
        Ok(Ok(now)) => now,
        Ok(Err(e)) => {
            return Err(e.context(format!("the daemon restarting in place onto {me} didn't answer; its log says why")));
        }
        Err(_) => bail!(
            "the daemon restarting in place onto {me} didn't answer within {} s; its log says why",
            crate::HELLO_WAIT.as_secs()
        ),
    };
    Ok(now)
}

/// `restarted onto 0.1.0+a1b2c3d (build …); 7 terminals kept; 1 old
/// holder draining`; `in_place`: `restarted onto 0.1.0+a1b2c3d (build …)
/// in place (pid 812); …`. `me`, this build, which `s` says runs now:
/// its version names the commit too.
fn summary(me: &BuildInfo, s: &DaemonStatus, in_place: bool) -> String {
    let how = if in_place { format!(" in place (pid {})", s.pid) } else { String::new() };
    let mut line = format!("restarted onto {me}{how}; {} kept", count(s.terminals.len(), "terminal"));
    let draining = s.holders.iter().filter(|h| !h.current && h.problem.is_none()).count();
    if draining > 0 {
        line.push_str(&format!("; {} draining", count(draining, "old holder")));
    }
    let unanswered = s.holders.iter().filter(|h| h.problem.is_some()).count();
    if unanswered > 0 {
        let unreachable = s.terminals.iter().filter(|t| t.unreachable).count();
        line.push_str(&format!(
            "; {} not answering ({} unreachable for now; see `yori holders`)",
            count(unanswered, "holder"),
            count(unreachable, "terminal")
        ));
    }
    if !s.lost.is_empty() {
        line.push_str(&format!("; lost: {}", s.lost.join(", ")));
    }
    if !s.ended.is_empty() {
        let ended: Vec<String> = s.ended.iter().map(ended).collect();
        line.push_str(&format!("; ended meanwhile: {}", ended.join(", ")));
    }
    line
}

/// `quitter (exit code 7)`.
fn ended(t: &yori_proto::EndedTerminal) -> String {
    match t.code {
        Some(c) => format!("{} (exit code {c})", t.name),
        None => format!("{} (no exit code)", t.name),
    }
}

#[cfg(test)]
mod tests;
