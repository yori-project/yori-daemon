//! `yori ls`: the sessions a daemon lists, each with its terminals.

use crate::machines::{self, Target};
use crate::{Conn, connect};
use anyhow::{Result, bail};
use yori_proto::{self as proto, ClientMsg, Role, ServerMsg, SessionInfo, TerminalInfo, TerminalState, id_address};

/// `yori ls`: this machine's sessions, another's (`--on`), or with `all`
/// this machine's and then every machine's this home dials, each under its
/// name (one that can't be reached says why, and the rest are listed).
pub(super) async fn ls(on: Option<&str>, all: bool, dials: &yori_client::Dials) -> Result<()> {
    if !all {
        return ls_one(on, dials).await;
    }
    ls_every(dials).await
}

/// `yori ls` of one machine: this one, or the one `on` names.
async fn ls_one(on: Option<&str>, dials: &yori_client::Dials) -> Result<()> {
    let mut conn = Target::of(on).await?.connect(dials).await?;
    let list = list(&mut conn).await?;
    if list.is_empty() {
        println!("no sessions; start one with `yori new`");
    }
    for line in listing(&list, conn.version >= proto::SEEN_SINCE) {
        println!("{line}");
    }
    Ok(())
}

/// `yori ls --all`: this machine's sessions, then every machine's this home
/// dials, each under its name.
async fn ls_every(dials: &yori_client::Dials) -> Result<()> {
    let mut here = connect().await?;
    let others = machines::machines(&mut here).await?;
    let mut targets = vec![(String::from("this machine"), Target::Here)];
    targets.extend(others.into_iter().map(|m| (m.name.clone(), Target::On(Box::new(m)))));
    let listed = futures_util::future::join_all(targets.iter().map(|(_, t)| async move {
        let mut conn = t.connect(dials).await?;
        let keeps_seen = conn.version >= proto::SEEN_SINCE;
        list(&mut conn).await.map(|l| (l, keeps_seen))
    }))
    .await;
    for ((name, _), sessions) in targets.iter().zip(listed) {
        match sessions {
            Ok((list, _)) if list.is_empty() => println!("{name}: no sessions"),
            Ok((list, keeps_seen)) => {
                println!("{name}:");
                for line in listing(&list, keeps_seen) {
                    println!("  {line}");
                }
            }
            Err(e) => println!("{name}: {e:#}"),
        }
    }
    Ok(())
}

/// The sessions the daemon lists for this connection: its snapshot. The
/// connection is subscribed from then on: each change comes as an event.
pub async fn list(conn: &mut Conn) -> Result<Vec<SessionInfo>> {
    match conn.request(|id| ClientMsg::Subscribe { id, session: None, after: None }).await? {
        ServerMsg::Snapshot { sessions, .. } => Ok(sessions),
        other => bail!("unexpected reply {other:?}"),
    }
}

/// `yori ls`: each session (its terminals, who is in it), then each of its
/// terminals indented under it (address, command, size, who drives and how
/// many are attached), each with its id last (`#9e3779b97f4a7c15`).
pub(crate) fn listing(list: &[SessionInfo], keeps_seen: bool) -> Vec<String> {
    let mut lines = Vec::new();
    for s in list {
        let members: Vec<String> = s.members.iter().map(|m| format!("{} ({})", m.name, role_word(m.role))).collect();
        let here = if members.is_empty() { "nobody in it".to_string() } else { members.join(", ") };
        lines.push(format!("{}\t{}\t{here}\t{}", s.name, count(s.terminals.len(), "terminal"), id_address(s.id)));
        for t in &s.terminals {
            lines.push(terminal_line(s, t, keeps_seen));
        }
    }
    lines
}

/// One terminal's line in `yori ls`, under its session `s`.
fn terminal_line(s: &SessionInfo, t: &TerminalInfo, keeps_seen: bool) -> String {
    let mut who = attached(s, t);
    push_state(&mut who, t.state);
    if t.keep && t.state != TerminalState::LostKept {
        who.push_str(", kept");
    }
    // Its agent's state and its parent.
    push_agent(&mut who, t, keeps_seen);
    push_parent(&mut who, s, t);
    let at = format!("  {}\t{}\t{}x{}\t{who}", t.address(&s.name), t.command, t.cols, t.rows);
    format!("{at}\t{}\t{}", program_words(t.program.as_ref()), id_address(t.id))
}

/// Who drives a terminal and how many are attached to it.
fn attached(s: &SessionInfo, t: &TerminalInfo) -> String {
    match (s.driver_of(t.id), s.watching(t.id).count()) {
        (_, 0) => "nobody attached".to_string(),
        (Some(d), n) => format!("{} drives, {n} attached", d.name),
        (None, n) => format!("nobody drives, {n} attached"),
    }
}

/// What a terminal's state adds to its line, where it isn't running.
fn push_state(who: &mut String, state: TerminalState) {
    match state {
        TerminalState::Running => {}
        TerminalState::Unreachable => who.push_str(", unreachable (its holder isn't answering)"),
        TerminalState::Exited { code: Some(code) } => who.push_str(&format!(", exited with code {code}")),
        TerminalState::Exited { code: None } => who.push_str(", exited"),
        TerminalState::Lost => who.push_str(", lost (its holder stopped)"),
        TerminalState::LostKept => who.push_str(", lost (kept): comes back as a shell when the daemon next starts"),
    }
}

/// What a terminal's agent adds to its line: its state and turns.
fn push_agent(who: &mut String, t: &TerminalInfo, keeps_seen: bool) {
    if let Some(a) = &t.agent {
        let state = match t.state {
            TerminalState::Running => {
                // A machine that keeps no seen: every turn counts as seen.
                let seen = if keeps_seen { a.seen } else { a.turn };
                yori_client::agents::State::of_report(a.state, a.turn, seen)
            }
            _ => yori_client::agents::State::Exited,
        };
        who.push_str(&format!(", agent {} ({})", state.label(), agent_words(a)));
    }
}

/// Whose helper a terminal is, if it is one.
fn push_parent(who: &mut String, s: &SessionInfo, t: &TerminalInfo) {
    if let Some(parent) = t.parent {
        let named = s.terminals.iter().find(|p| p.id == parent).map(|p| p.address(&s.name));
        who.push_str(&format!(", helper of {}", named.unwrap_or_else(|| id_address(parent))));
    }
}

/// What `yori ls` says of a terminal's agent: its reported
/// state and turns, `working, turn 3`, or `blocked (permission), turn 2`.
fn agent_words(a: &yori_proto::AgentInfo) -> String {
    let state = match a.state {
        yori_proto::AgentState::Idle => "idle",
        yori_proto::AgentState::Working => "working",
        yori_proto::AgentState::Done => "done",
        yori_proto::AgentState::Blocked => "blocked",
        yori_proto::AgentState::Error => "error",
    };
    let needs = match a.needs {
        Some(yori_proto::AgentNeeds::Permission) => " (permission)",
        Some(yori_proto::AgentNeeds::Question) => " (question)",
        Some(yori_proto::AgentNeeds::Auth) => " (auth)",
        None => "",
    };
    format!("{state}{needs}, turn {}", a.turn)
}

/// What `yori ls` says runs in a terminal's foreground: `vim`, a script
/// with its interpreter (`agent.py (python3.12)`), or `-` while nothing
/// is known (or its program has ended).
fn program_words(program: Option<&yori_proto::Program>) -> String {
    match program {
        None => "-".into(),
        Some(yori_proto::Program { name, script: None }) => name.clone(),
        Some(yori_proto::Program { name, script: Some(script) }) => format!("{script} ({name})"),
    }
}

pub(crate) fn role_word(role: Role) -> &'static str {
    match role {
        Role::Viewer => "viewer",
        Role::Editor => "editor",
        Role::Owner => "owner",
    }
}

/// `1 terminal`, `3 terminals`.
pub(super) fn count(n: usize, what: &str) -> String {
    if n == 1 { format!("1 {what}") } else { format!("{n} {what}s") }
}
