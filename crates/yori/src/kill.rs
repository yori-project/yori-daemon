//! `yori kill`: ending a terminal, or every one in a session, and waiting
//! until it has ended.

use crate::Conn;
use crate::ls::{count, list};
use crate::machines::Target;
use anyhow::{Result, bail};
use yori_proto::{ClientMsg, ServerMsg, SessionInfo, TerminalState};

/// How long `yori kill` waits for the program to end: longer than the
/// holder's hangup, terminate, kill sequence.
const KILL_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// The id of the terminal `address` names in `list`, as the daemon finds
/// it: only so `yori kill` knows what to wait for. The daemon decides what
/// is ended.
fn named(list: &[SessionInfo], address: &str) -> Option<u64> {
    let (session, which) = address.split_once('/').map_or((address, None), |(s, t)| (s, Some(t)));
    let by_id = yori_proto::parse_id(session);
    if which.is_none()
        && let Some(id) = by_id
        && let Some(t) = list.iter().flat_map(|s| &s.terminals).find(|t| t.id == id)
    {
        return Some(t.id);
    }
    let s = list.iter().find(|s| s.name == session || Some(s.id) == by_id)?;
    let t = match which {
        None => match s.terminals.as_slice() {
            [only] => only,
            _ => return None,
        },
        Some(w) => {
            s.terminals.iter().find(|t| w.parse::<u32>().ok() == Some(t.number) || t.name.as_deref() == Some(w))?
        }
    };
    Some(t.id)
}

/// `yori kill`: end one terminal, or with `all` every running one in a
/// session. The daemon answers once it has asked the program to end; a
/// program may take a moment to end (it is hung up, then terminated, then
/// killed: sessions.md), so this follows the events until what was ended is
/// listed as exited (or has left the listing), and says "ended" only then.
pub(super) async fn kill(on: &Target, target: &str, all: bool, dials: &yori_client::Dials) -> Result<()> {
    let mut conn = on.connect(dials).await?;
    let before = list(&mut conn).await?;
    let ending = ask_to_end(&mut conn, &before, target, all).await?;
    wait_until_ended(&mut conn, &ending, target).await?;
    if all {
        println!("ended {} in {target}", count(ending.len(), "terminal"));
    } else {
        println!("ended {target}");
    }
    Ok(())
}

/// Ask the daemon to end `target` (with `all`, every running terminal in
/// that session), `before` being what it listed: the ids of the terminals
/// it is ending.
async fn ask_to_end(conn: &mut Conn, before: &[SessionInfo], target: &str, all: bool) -> Result<Vec<u64>> {
    let ending: Vec<u64> = if all {
        conn.request(|id| ClientMsg::KillAll { id, session: target.into() }).await?;
        let session = before.iter().filter(|s| s.name == target || Some(s.id) == yori_proto::parse_id(target));
        let running = session.flat_map(|s| s.terminals.iter().filter(|t| !ended(&t.state)));
        running.map(|t| t.id).collect()
    } else {
        match conn.request(|id| ClientMsg::Kill { id, terminal: target.into() }).await {
            Ok(_) => {}
            Err(e) if !target.contains('/') && format!("{e:#}").contains("so say which one") => {
                bail!("{e:#} (or end every one of them: `yori kill {target} --all`)")
            }
            Err(e) => return Err(e),
        }
        named(before, target).into_iter().collect()
    };
    Ok(ending)
}

/// Follow the daemon's events until none of `ending` is listed as running,
/// for at most [`KILL_WAIT`].
async fn wait_until_ended(conn: &mut Conn, ending: &[u64], target: &str) -> Result<()> {
    // A fresh snapshot (events that came with the answers were passed
    // over), then the events after it, applied to it as they come.
    let mut now = list(conn).await?;
    let deadline = tokio::time::Instant::now() + KILL_WAIT;
    let listed = |now: &[SessionInfo]| {
        ending.iter().any(|id| now.iter().flat_map(|s| &s.terminals).any(|t| t.id == *id && !ended(&t.state)))
    };
    while listed(&now) {
        let next = tokio::time::timeout_at(deadline, conn.recv()).await;
        let Ok(next) = next else { bail!("{target} is still running {} s after it was ended", KILL_WAIT.as_secs()) };
        match next? {
            (0, ServerMsg::Event { change, .. }) => change.apply(&mut now),
            // Fell behind: a fresh listing replaces what it had.
            (0, ServerMsg::Snapshot { id: None, sessions, .. }) => now = sessions,
            _ => {}
        }
    }
    Ok(())
}

/// Its program has ended (exited, or lost).
fn ended(state: &TerminalState) -> bool {
    matches!(state, TerminalState::Exited { .. } | TerminalState::Lost | TerminalState::LostKept)
}
