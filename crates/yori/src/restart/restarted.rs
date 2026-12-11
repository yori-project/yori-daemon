//! After the running daemon has handed over: this build's daemon started
//! (or the running one's process restarted in place onto it), checked to
//! be this build, and what happened said.

use super::{RESTARTED_ONTO, START_WAIT};
use crate::home;
use crate::ls::count;
use anyhow::{Result, bail};
use yori_client::files_not_read_lines;
use yori_proto::{BuildInfo, ClientMsg, DaemonStatus, ServerMsg};

/// The running daemon has handed `terminals` over and exits once
/// `running` closes: start this build's daemon, and say what happened.
pub(super) async fn after_handover(me: &BuildInfo, terminals: u32, running: super::Running) -> Result<()> {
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
    say_restarted(me, &now, false);
    Ok(())
}

/// The running daemon (`before`) replaces itself with this build in its
/// own process: wait for it on the same
/// socket (where this waits in the backlog meanwhile), and say what
/// happened. If its exec failed, it carries on as the build it was.
pub(super) async fn in_place(me: &BuildInfo, before: &DaemonStatus) -> Result<()> {
    let now = restarted_status(me).await?;
    if now.build.build == me.build && now.pid == before.pid {
        say_restarted(me, &now, true);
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
        // If its exec failed it carries on as the build it was, whose
        // major this build's hello settles as with any daemon.
        let mut conn = crate::hello(home::wait_for_daemon(START_WAIT).await?).await?;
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

/// Say that this build, `me`, runs now, as `s` says (`in_place`:
/// [`summary`]), then each file it left as it is or set aside, as `yori
/// holders` says them.
fn say_restarted(me: &BuildInfo, s: &DaemonStatus, in_place: bool) {
    println!("{}", summary(me, s, in_place));
    for line in files_not_read_lines(&s.files_not_read()) {
        println!("{line}");
    }
}

/// `restarted onto 0.1.0+a1b2c3d (build …); 7 terminals kept; 1 old
/// holder draining`; `in_place`: `restarted onto 0.1.0+a1b2c3d (build …)
/// in place (pid 812); …`. `me`, this build, which `s` says runs now:
/// its version names the commit too.
pub(super) fn summary(me: &BuildInfo, s: &DaemonStatus, in_place: bool) -> String {
    let how = if in_place { format!(" in place (pid {})", s.pid) } else { String::new() };
    let mut line = format!("{RESTARTED_ONTO} {me}{how}; {} kept", count(s.terminals.len(), "terminal"));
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
pub(super) fn ended(t: &yori_proto::EndedTerminal) -> String {
    match t.code {
        Some(c) => format!("{} (exit code {c})", t.name),
        None => format!("{} (no exit code)", t.name),
    }
}
