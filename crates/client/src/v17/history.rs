//! Session histories: what [`crate::Client::session_history`] and
//! [`crate::Client::ended_sessions`] ask the daemon, and its entries in the
//! client crate's types.

use super::Core;
use super::attachment::{control_move, person};
use super::role;
use crate::history::{EndedSession, Happened, HistoryEntry, HistoryPage};
use crate::sharing::InviteId;
use crate::{Error, SessionId, TerminalId};
use yori_proto::{self as proto, ClientMsg, ServerMsg};

impl Core {
    /// `SessionHistory`.
    pub async fn session_history(&self, session: &str, before: Option<u64>, limit: u32) -> Result<HistoryPage, Error> {
        let session = session.to_string();
        let answer = self.ask(move |id| ClientMsg::SessionHistory { id, session, before, limit }).await?;
        let ServerMsg::SessionHistory { entries, more, .. } = answer else {
            return Err(Error::NotAnswered("the daemon answered a session's history with something else".into()));
        };
        Ok(HistoryPage { entries: entries.into_iter().map(entry).collect(), more })
    }

    /// `SessionsEnded`.
    pub async fn ended_sessions(&self) -> Result<Vec<EndedSession>, Error> {
        let ServerMsg::SessionsEnded { sessions, .. } = self.ask(|id| ClientMsg::SessionsEnded { id }).await? else {
            return Err(Error::NotAnswered("the daemon answered the ended sessions with something else".into()));
        };
        Ok(sessions
            .into_iter()
            .map(|s| EndedSession {
                id: SessionId::new(proto::id_address(s.id)),
                name: s.name,
                ended: s.ended,
                entries: s.entries,
            })
            .collect())
    }
}

/// A history entry in the client crate's types.
pub(crate) fn entry(e: proto::HistoryEntry) -> HistoryEntry {
    let what = match e.what {
        proto::Happened::Joined { who, role: r, invite } => {
            Happened::Joined { who: person(who), role: role(r), invite: invite.map(InviteId) }
        }
        proto::Happened::Left { who } => Happened::Left { who: person(who) },
        proto::Happened::Role { who, was, now, by } => {
            Happened::Role { who: person(who), was: was.map(role), now: now.map(role), by: by.map(person) }
        }
        proto::Happened::InviteMade { invite, by, role: r, seconds } => {
            Happened::InviteMade { invite: InviteId(invite), by: person(by), role: role(r), seconds }
        }
        proto::Happened::InviteUsed { invite, by, role: r } => {
            Happened::InviteUsed { invite: InviteId(invite), by: person(by), role: role(r) }
        }
        proto::Happened::InviteEnded { invite, how, by } => {
            Happened::InviteEnded { invite: InviteId(invite), how: super::sharing::invite_end(how), by: by.map(person) }
        }
        proto::Happened::Dropped { entries } => Happened::Dropped { entries },
        proto::Happened::TypingDropped { entries } => Happened::TypingDropped { entries },
        proto::Happened::SessionEnded => Happened::SessionEnded,
        other => terminal_entry(other),
    };
    HistoryEntry { number: e.number, at: e.at, what }
}

fn terminal_entry(what: proto::Happened) -> Happened {
    let terminal = |id: u64| TerminalId::new(proto::id_address(id));
    match what {
        proto::Happened::Control { terminal: t, address, moved } => {
            Happened::Control { terminal: terminal(t), address, moved: control_move(moved) }
        }
        proto::Happened::TerminalStarted { terminal: t, address, by, command, conversation, folder } => {
            Happened::TerminalStarted {
                terminal: terminal(t),
                address,
                by: by.map(person),
                command,
                conversation,
                folder: folder.map(std::path::PathBuf::from),
            }
        }
        proto::Happened::TerminalEnded { terminal: t, address, code, by } => {
            Happened::TerminalEnded { terminal: terminal(t), address, code, by: by.map(person) }
        }
        proto::Happened::TerminalLost { terminal: t, address } => {
            Happened::TerminalLost { terminal: terminal(t), address }
        }
        proto::Happened::TerminalRemoved { terminal: t, address, by } => {
            Happened::TerminalRemoved { terminal: terminal(t), address, by: by.map(person) }
        }
        proto::Happened::TerminalKept { terminal: t, address, keep, by } => {
            Happened::TerminalKept { terminal: terminal(t), address, keep, by: person(by) }
        }
        proto::Happened::HelperStarted { terminal: t, address, parent, parent_address, by } => {
            Happened::HelperStarted {
                terminal: terminal(t),
                address,
                parent: terminal(parent),
                parent_address,
                by: person(by),
            }
        }
        proto::Happened::TypedInto { terminal: t, address, by, from, from_address, times, last } => {
            Happened::TypedInto {
                terminal: terminal(t),
                address,
                by: person(by),
                from: from.map(terminal),
                from_address,
                times,
                last,
            }
        }
        proto::Happened::TakenPrivate { terminal: t, address, to, by } => {
            Happened::TakenPrivate { terminal: terminal(t), address, to, by: person(by) }
        }
        proto::Happened::MicUsed { terminal: t, address, by, times, last } => {
            Happened::MicUsed { terminal: terminal(t), address, by: person(by), times, last }
        }
        _ => unreachable!("session-level entry handled by caller"),
    }
}

impl Core {
    pub fn subscribe_history(&self) -> tokio::sync::broadcast::Receiver<crate::HistoryNews> {
        self.history.subscribe()
    }
}
