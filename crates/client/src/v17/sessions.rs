//! The daemon's listing as the app's types ([`sessions`]), told to every
//! session list and pin list as it changes ([`Core::publish`]), and the
//! terminals found in it by id or address.

use super::listing::Began;
use super::{Core, attachment, checked_end, role, structure};
use crate::{Fingerprint, Member, MemberId, Program, Session, SessionId, Size, Terminal, TerminalId, TerminalState};
use std::collections::HashMap;
use std::path::PathBuf;
use yori_proto::{self as proto, MemberInfo, SessionInfo};

impl Core {
    /// The listing, as the app's types, to every session list and pin list
    /// (if it changed), as the connection was told it.
    pub(super) fn publish(&self) {
        let (sessions, pins) = match self.listing.lock().unwrap().as_ref() {
            Some(listing) => {
                let sessions = sessions(&listing.sessions, &listing.began);
                (sessions, listing.pins.as_ref().map(structure::pins))
            }
            None => return,
        };
        self.sessions.send_if_modified(|now| {
            let changed = *now != sessions;
            if changed {
                *now = sessions;
            }
            changed
        });
        self.pins.send_if_modified(|now| {
            let changed = *now != pins;
            if changed {
                *now = pins;
            }
            changed
        });
    }
}

/// The daemon's listing as the app's types, as this connection is told
/// it: who is "you" as its daemon decides it. A session sent without its
/// role, which every daemon able to connect says, is left out (logged as
/// it arrived: [`super::listing`]), never the whole listing.
pub(super) fn sessions(list: &[SessionInfo], began: &HashMap<u64, Began>) -> Vec<Session> {
    let member = |m: &MemberInfo| Member {
        id: MemberId(m.id),
        name: m.name.clone(),
        fingerprint: m.fingerprint.map(|f| Fingerprint(f.0)),
        role: role(m.role),
        is_you: m.you,
        counted_as: m.counted_as.clone().map(checked_end::watcher),
        this_connection: m.this_connection,
    };
    list.iter()
        .filter_map(|s| {
            let role_here = s.role?;
            let session = SessionId::new(proto::id_address(s.id));
            let terminals = s
                .terminals
                .iter()
                .map(|t| Terminal {
                    id: TerminalId::new(proto::id_address(t.id)),
                    session: session.clone(),
                    name: t.name.clone().unwrap_or_else(|| t.number.to_string()),
                    folder: t.folder.clone().map(PathBuf::from),
                    command: t.command.clone(),
                    title: t.title.clone().filter(|t| !t.is_empty()),
                    size: Size::new(t.cols, t.rows),
                    state: terminal_state(&t.state),
                    driver: s.driver_of(t.id).map(member),
                    watchers: s.watching(t.id).map(member).collect(),
                    keep: t.keep,
                    program: t.program.as_ref().map(|p| Program { name: p.name.clone(), script: p.script.clone() }),
                    started_by: t.started_by.clone().map(attachment::person),
                    agent: t.agent.as_ref().map(|a| agent(a, began.get(&t.id))),
                    parent: t.parent.map(|p| TerminalId::new(proto::id_address(p))),
                    conversation: t.conversation.clone(),
                    ports: t.ports.clone(),
                })
                .collect();
            Some(Session {
                id: session,
                name: s.name.clone(),
                terminals,
                structure: structure::structure(&s.structure),
                role: role(role_here),
                shared: s.shared,
            })
        })
        .collect()
}

/// A listed terminal's state as the app's types.
fn terminal_state(state: &proto::TerminalState) -> TerminalState {
    match state {
        proto::TerminalState::Running => TerminalState::Running,
        proto::TerminalState::Exited { code, ended_by } => {
            TerminalState::Exited { code: *code, ended_by: ended_by.clone().map(attachment::person) }
        }
        proto::TerminalState::Unreachable => TerminalState::Unreachable,
        proto::TerminalState::Lost => TerminalState::Lost,
        proto::TerminalState::LostKept => TerminalState::LostKept,
    }
}

/// A listed terminal's agent as the app's types: how long its state had
/// held when this client heard it as `began` says, if it was heard.
fn agent(a: &proto::AgentInfo, began: Option<&Began>) -> crate::Agent {
    crate::Agent {
        state: a.state,
        needs: a.needs,
        app: a.app.clone(),
        title: a.title.clone(),
        msg: a.msg.clone(),
        progress: a.progress,
        turn: a.turn,
        held_when_heard: began.map_or(std::time::Duration::from_secs(a.since), |b| b.held),
        heard: began.map_or_else(std::time::Instant::now, |b| b.heard),
        seen: a.seen,
        asked_at: a.asked_at,
        moved_since_asked: a.moved_since_asked,
    }
}

/// The terminal `key` names in `sessions`: by its id, or by its address
/// (`<session>/<terminal>`, or `<session>` alone when it has one).
pub(crate) fn find<'a>(sessions: &'a [Session], key: &str) -> Option<&'a Terminal> {
    let all = || sessions.iter().flat_map(|s| &s.terminals);
    all().find(|t| t.id.as_str() == key).or_else(|| at_address(sessions, key).map(|(_, t)| t))
}

/// The session and terminal at `address`.
pub(super) fn at_address<'a>(sessions: &'a [Session], address: &str) -> Option<(&'a Session, &'a Terminal)> {
    let (session, terminal) = match address.split_once('/') {
        Some((session, terminal)) => (session, Some(terminal)),
        None => (address, None),
    };
    let s = sessions.iter().find(|s| s.name == session || s.id.as_str() == session)?;
    let t = match terminal {
        Some(terminal) => s.terminals.iter().find(|t| t.name == terminal || t.id.as_str() == terminal)?,
        None if s.terminals.len() == 1 => &s.terminals[0],
        None => return None,
    };
    Some((s, t))
}
