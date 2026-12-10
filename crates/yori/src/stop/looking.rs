//! Looking at the home: reading its lock and connecting to its socket, as
//! the decision table asks ([`super::decision`]), again and again until it
//! decides or the wait ends. The connection is half-closed and never says
//! hello: a daemon that serves closes it as soon as it accepts it and reads
//! its end, and only a daemon serving accepts. A connection reset, as it
//! is made or while waiting (the listener went away), is a look that found
//! nothing listening.

use super::Home;
use super::decision::{Decision, ListenerSeen, Look, Looked, Time, decide, once_more_before_refusing};
use super::lock;
use super::outcome::Outcome;
use anyhow::{Context as _, Result};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::UnixStream;
use tokio::time::Instant;

/// The first wait between looks, doubling up to [`MOST_PAUSE`]: a socket
/// says nothing when someone starts listening on it.
const FIRST_PAUSE: Duration = Duration::from_millis(10);

/// The longest wait between looks.
const MOST_PAUSE: Duration = Duration::from_millis(200);

/// The daemon found: its pid, and the connection it took, which names the
/// process listening.
pub(super) struct Found {
    pub pid: u32,
    pub stream: UnixStream,
}

/// What finding came to.
pub(super) enum Finding {
    Found(Found),
    /// Nothing to signal: not running, or refused.
    Done(Outcome),
}

/// Look at `home` until a decision, or `deadline`.
pub(super) async fn find(home: &Home, deadline: Instant) -> Result<Finding> {
    let mut pause = FIRST_PAUSE;
    let mut looked = Looked::First;
    loop {
        let seen = look(home, deadline).await?;
        let decided = decide(&seen.look, my_uid(), time_at(deadline));
        let decision = once_more_before_refusing(decided.clone(), looked);
        if decision != decided {
            looked = Looked::Again;
        }
        match (decision, seen.stream) {
            (Decision::Found(pid), Some(stream)) => return Ok(Finding::Found(Found { pid, stream })),
            (Decision::Done(outcome), _) => return Ok(Finding::Done(outcome)),
            _ => {}
        }
        tokio::time::sleep(pause.min(deadline.saturating_duration_since(Instant::now()))).await;
        pause = (pause * 2).min(MOST_PAUSE);
    }
}

/// The last check before the signal: one more look finds the daemon `pid`
/// still holding the lock, listening and taking a connection, which it has
/// until `deadline` to take (a time of its own: the daemon was found
/// serving, and finding it may have used the whole wait).
pub(super) async fn still_serving(home: &Home, pid: u32, deadline: Instant) -> Result<bool> {
    let seen = look(home, deadline).await?;
    Ok(decide(&seen.look, my_uid(), time_at(deadline)) == Decision::Found(pid))
}

/// What a look saw, and its connection, while something listens.
struct Seen {
    look: Look,
    stream: Option<UnixStream>,
}

/// Read the lock, connect to the socket, and wait (until `deadline`) for
/// the listener to take the connection if the table says to.
async fn look(home: &Home, deadline: Instant) -> Result<Seen> {
    let lock = lock::seen(&home.lock).with_context(|| format!("reading {}", home.lock.display()))?;
    let connecting = || format!("connecting to {}", home.socket.display());
    let Some((mut stream, pid, uid)) = connect(&home.socket).await.with_context(connecting)? else {
        return Ok(Seen { look: Look { lock, listener: ListenerSeen::Nothing }, stream: None });
    };
    let mut listener = ListenerSeen::Listens { pid, uid, accepted: false };
    if decide(&Look { lock, listener }, my_uid(), Time::Left) == Decision::WaitForClose {
        match closed_by(&mut stream, deadline).await.with_context(connecting)? {
            Closed::Accepted => listener = ListenerSeen::Listens { pid, uid, accepted: true },
            Closed::Reset => return Ok(Seen { look: Look { lock, listener: ListenerSeen::Nothing }, stream: None }),
            Closed::NotYet => {}
        }
    }
    Ok(Seen { look: Look { lock, listener }, stream: Some(stream) })
}

/// A connection to `socket`, and the pid and uid of the process listening
/// there, as the kernel says; `None` if nothing listens.
async fn connect(socket: &Path) -> std::io::Result<Option<(UnixStream, u32, u32)>> {
    let stream = match UnixStream::connect(socket).await {
        Ok(stream) => stream,
        Err(e) if nothing_listens(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    let peer = stream.peer_cred()?;
    let pid = peer.pid().and_then(|pid| u32::try_from(pid).ok());
    let pid = pid.ok_or_else(|| std::io::Error::from(std::io::ErrorKind::Unsupported))?;
    Ok(Some((stream, pid, peer.uid())))
}

/// Connecting found nothing listening: no socket file, refused, or the
/// listener went away with the connection still waiting to be taken (a
/// daemon stopping), which the kernel says as a reset before `connect`
/// returns.
fn nothing_listens(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::{ConnectionRefused, NotFound};
    matches!(e.kind(), NotFound | ConnectionRefused) || is_gone(e)
}

/// How a half-closed connection ended.
enum Closed {
    /// The listener took it and closed it.
    Accepted,
    /// The listener went away.
    Reset,
    /// Neither, by the deadline.
    NotYet,
}

/// Half-close `stream` and read it to its end, until `deadline`.
async fn closed_by(stream: &mut UnixStream, deadline: Instant) -> std::io::Result<Closed> {
    let ended = async {
        stream.shutdown().await?;
        let mut sink = [0u8; 256];
        while stream.read(&mut sink).await? > 0 {}
        Ok(())
    };
    match tokio::time::timeout_at(deadline, ended).await {
        Ok(Ok(())) => Ok(Closed::Accepted),
        Ok(Err(e)) if is_gone(&e) => Ok(Closed::Reset),
        Ok(Err(e)) => Err(e),
        Err(_) => Ok(Closed::NotYet),
    }
}

/// The other end went away.
fn is_gone(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::{BrokenPipe, ConnectionReset, NotConnected};
    matches!(e.kind(), ConnectionReset | NotConnected | BrokenPipe)
}

/// Whether the wait ending at `deadline` has time left.
fn time_at(deadline: Instant) -> Time {
    if Instant::now() < deadline { Time::Left } else { Time::Up }
}

fn my_uid() -> u32 {
    // SAFETY: getuid has no preconditions.
    unsafe { libc::getuid() }
}

#[cfg(test)]
mod tests;
