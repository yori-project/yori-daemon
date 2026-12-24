//! Sessions, each way: the subscription and what answers it (a snapshot,
//! then every change as an event), starting a session, joining, leaving and
//! ending one, and the reason a connection is hung up on.

use super::areas::{self, Area, Taken};
use super::checked::{required, u16_of};
use super::listing::{
    conversation_of, member_of, session_of, terminal_of, wire_conversation, wire_member, wire_session, wire_terminal,
};
use super::people::{maybe_person_of, role_of, wire_person, wire_role};
use super::terminals::{command_of, wire_command};
use crate::utf8_bytes::maybe_text_of_bytes;
use crate::wire::yori::client::m1 as wire;
use crate::{Change, ClientMsg, Resume, ServerMsg};
use anyhow::Result;
use wire::change::Change as Case;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    change,
    wire_change,
    #[cfg(test)]
    carries: super::areas::Carries {
        requests: &["Subscribe", "Create", "ForkConversation", "Join", "Leave", "KillAll"],
        to_clients: &[
            "Snapshot",
            "Resumed",
            "Event",
            "Missed",
            "Joined",
            "LetInNoMore",
            "ForkCreated",
            "ForkUncertain",
        ],
    },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let read = match case {
        ToDaemon::Subscribe(s) => Ok(ClientMsg::Subscribe {
            id,
            session: s.session,
            after: s.after.map(|r| Resume { epoch: r.epoch, seq: r.seq }),
        }),
        ToDaemon::Create(c) => create_of(id, c),
        ToDaemon::ForkConversation(fork) => fork_conversation_of(id, fork),
        ToDaemon::Join(j) => Ok(ClientMsg::Join { id, session: j.session }),
        ToDaemon::Leave(l) => Ok(ClientMsg::Leave { id, session: l.session }),
        ToDaemon::KillAll(k) => Ok(ClientMsg::KillAll { id, session: k.session }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn create_of(id: u64, c: wire::Create) -> Result<ClientMsg> {
    Ok(ClientMsg::Create {
        id,
        name: c.name,
        command: command_of(c.command)?,
        cwd: maybe_text_of_bytes("the working folder", c.cwd)?,
        cols: u16_of("cols", c.cols)?,
        rows: u16_of("rows", c.rows)?,
        keep: c.keep,
        conversation: c.conversation.map(conversation_of),
    })
}

fn fork_conversation_of(id: u64, fork: wire::ForkConversation) -> Result<ClientMsg> {
    Ok(ClientMsg::ForkConversation {
        id,
        terminal: fork.terminal,
        cols: u16_of("cols", fork.cols)?,
        rows: u16_of("rows", fork.rows)?,
        keep: fork.keep,
    })
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::Subscribe { session, after, .. } => ToDaemon::Subscribe(wire::Subscribe {
            session: session.clone(),
            after: after.map(|r| wire::Resume { epoch: r.epoch, seq: r.seq }),
        }),
        ClientMsg::Create { name, command, cwd, cols, rows, keep, conversation, .. } => {
            ToDaemon::Create(wire::Create {
                name: name.clone(),
                command: wire_command(command),
                cwd: cwd.clone().map(String::into_bytes),
                cols: (*cols).into(),
                rows: (*rows).into(),
                keep: *keep,
                conversation: conversation.as_ref().map(wire_conversation),
            })
        }
        ClientMsg::ForkConversation { terminal, cols, rows, keep, .. } => {
            ToDaemon::ForkConversation(wire::ForkConversation {
                terminal: terminal.clone(),
                cols: (*cols).into(),
                rows: (*rows).into(),
                keep: *keep,
            })
        }
        ClientMsg::Join { session, .. } => ToDaemon::Join(wire::Join { session: session.clone() }),
        ClientMsg::Leave { session, .. } => ToDaemon::Leave(wire::Leave { session: session.clone() }),
        ClientMsg::KillAll { session, .. } => ToDaemon::KillAll(wire::KillAll { session: session.clone() }),
        _ => return None,
    })
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::Snapshot(s) => snapshot_of(id, s),
        FromDaemon::ForkCreated(fork) => {
            Ok(ServerMsg::ForkCreated { id, session: fork.session, terminal: fork.terminal })
        }
        FromDaemon::ForkUncertain(_) => Ok(ServerMsg::ForkUncertain { id }),
        FromDaemon::Resumed(r) => Ok(ServerMsg::Resumed { id, seq: r.seq }),
        FromDaemon::Event(e) => event_of(e),
        FromDaemon::Missed(_) => Ok(ServerMsg::Missed),
        FromDaemon::Joined(j) => required("the session joined", j.session)
            .and_then(session_of)
            .map(|session| ServerMsg::Joined { id, session }),
        FromDaemon::LetInNoMore(l) => Ok(ServerMsg::LetInNoMore { why: l.why }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn snapshot_of(id: u64, s: wire::Snapshot) -> Result<ServerMsg> {
    let mut pins = None;
    areas::snapshot_parts(&s, &mut pins)?;
    Ok(ServerMsg::Snapshot {
        // Id 0: after `Missed`, answering no request.
        id: (id != 0).then_some(id),
        epoch: s.epoch,
        seq: s.seq,
        sessions: s.sessions.into_iter().map(session_of).collect::<Result<_>>()?,
        pins,
    })
}

/// An event: one whose change this build doesn't know is an error, which
/// the client passes over; the next event then shows it a gap, and it
/// takes a fresh snapshot, so nothing is missed.
fn event_of(e: wire::Event) -> Result<ServerMsg> {
    let change = required("the event's change", e.change.and_then(|c| c.change))?;
    Ok(ServerMsg::Event { seq: e.seq, change: areas::change(change)? })
}

/// A change of a session's listing, read.
fn change(change: Case) -> Taken<Change, Case> {
    let read = match change {
        Case::SessionAdded(s) => session_of(s).map(Change::SessionAdded),
        Case::SessionRemoved(session) => Ok(Change::SessionRemoved { session }),
        Case::Member(m) => required("the member", m.member)
            .and_then(member_of)
            .map(|member| Change::Member { session: m.session, member }),
        Case::MemberLeft(m) => Ok(Change::MemberLeft { session: m.session, member: m.member }),
        Case::Terminal(t) => required("the terminal", t.terminal)
            .and_then(terminal_of)
            .map(|terminal| Change::Terminal { session: t.session, terminal }),
        Case::TerminalRemoved(t) => {
            maybe_person_of(t.by).map(|by| Change::TerminalRemoved { session: t.session, terminal: t.terminal, by })
        }
        Case::Role(r) => role_of(r.role).map(|role| Change::Role { session: r.session, role }),
        Case::Shared(s) => Ok(Change::Shared { session: s.session, shared: s.shared }),
        // Another area's change, which that area reads.
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    if let ServerMsg::ForkCreated { session, terminal, .. } = msg {
        return Some(FromDaemon::ForkCreated(wire::ForkCreated { session: *session, terminal: *terminal }));
    }
    if matches!(msg, ServerMsg::ForkUncertain { .. }) {
        return Some(FromDaemon::ForkUncertain(wire::ForkUncertain {}));
    }
    Some(match msg {
        ServerMsg::Snapshot { epoch, seq, sessions, pins, .. } => {
            let sessions = sessions.iter().map(wire_session).collect();
            let mut snapshot = wire::Snapshot { epoch: *epoch, seq: *seq, sessions, pins: None };
            areas::wire_snapshot_parts(pins, &mut snapshot);
            FromDaemon::Snapshot(snapshot)
        }
        ServerMsg::Resumed { seq, .. } => FromDaemon::Resumed(wire::Resumed { seq: *seq }),
        // A change no area of major 1 carries yet goes as one the client
        // doesn't know, so its seq still comes.
        ServerMsg::Event { seq, change } => FromDaemon::Event(wire::Event {
            seq: *seq,
            change: Some(wire::Change { change: areas::wire_change(change) }),
        }),
        ServerMsg::Missed => FromDaemon::Missed(wire::Missed {}),
        ServerMsg::Joined { session, .. } => FromDaemon::Joined(wire::Joined { session: Some(wire_session(session)) }),
        ServerMsg::LetInNoMore { why } => FromDaemon::LetInNoMore(wire::LetInNoMore { why: why.clone() }),
        _ => return None,
    })
}

/// A change of a session's listing, said.
fn wire_change(change: &Change) -> Option<Case> {
    Some(match change {
        Change::SessionAdded(s) => Case::SessionAdded(wire_session(s)),
        Change::SessionRemoved { session } => Case::SessionRemoved(*session),
        Change::Member { session, member } => {
            Case::Member(wire::change::Member { session: *session, member: Some(wire_member(member)) })
        }
        Change::MemberLeft { session, member } => {
            Case::MemberLeft(wire::change::MemberLeft { session: *session, member: *member })
        }
        Change::Terminal { session, terminal } => {
            Case::Terminal(wire::change::Terminal { session: *session, terminal: Some(wire_terminal(terminal)) })
        }
        Change::TerminalRemoved { session, terminal, by } => Case::TerminalRemoved(wire::change::TerminalRemoved {
            session: *session,
            terminal: *terminal,
            by: by.as_ref().map(wire_person),
        }),
        Change::Role { session, role } => {
            Case::Role(wire::change::OwnRole { session: *session, role: wire_role(*role).into() })
        }
        Change::Shared { session, shared } => Case::Shared(wire::change::Shared { session: *session, shared: *shared }),
        _ => return None,
    })
}
