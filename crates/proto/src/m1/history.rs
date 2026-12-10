//! Each session's history, each way: asking for a page of its entries
//! and for the sessions removed whose history is kept, their answers, and
//! each new entry as it is recorded. What an entry records is
//! [`happened`]'s.

mod happened;

use super::areas::{Area, Taken};
use super::checked::required;
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, EndedSession, HistoryEntry, ServerMsg};
use anyhow::{Context, Result};
use happened::{NO_HAPPENED, happened_of, wire_happened};
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries {
        requests: &["SessionHistory", "SessionsEnded"],
        to_clients: &["SessionHistory", "SessionsEnded", "HistoryAdded"],
    },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let read = match case {
        ToDaemon::SessionHistory(h) => {
            ClientMsg::SessionHistory { id, session: h.session, before: h.before, limit: h.limit }
        }
        ToDaemon::SessionsEnded(_) => ClientMsg::SessionsEnded { id },
        other => return Taken::Not(other),
    };
    Taken::Mine(Ok(read))
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::SessionHistory { session, before, limit, .. } => {
            ToDaemon::SessionHistory(wire::SessionHistory { session: session.clone(), before: *before, limit: *limit })
        }
        ClientMsg::SessionsEnded { .. } => ToDaemon::SessionsEnded(wire::SessionsEnded {}),
        _ => return None,
    })
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::SessionHistory(page) => {
            entries_of(page.entries).map(|entries| ServerMsg::SessionHistory { id, entries, more: page.more })
        }
        FromDaemon::SessionsEnded(list) => {
            Ok(ServerMsg::SessionsEnded { id, sessions: list.sessions.into_iter().map(ended_of).collect() })
        }
        FromDaemon::HistoryAdded(added) => required("the new entry", added.entry)
            .and_then(entry_of)
            .map(|entry| ServerMsg::HistoryAdded { session: added.session, entry }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::SessionHistory { entries, more, .. } => FromDaemon::SessionHistory(wire::HistoryPage {
            entries: entries.iter().map(wire_entry).collect(),
            more: *more,
        }),
        ServerMsg::SessionsEnded { sessions, .. } => {
            FromDaemon::SessionsEnded(wire::EndedSessionList { sessions: sessions.iter().map(wire_ended).collect() })
        }
        ServerMsg::HistoryAdded { session, entry } => {
            FromDaemon::HistoryAdded(wire::HistoryAdded { session: *session, entry: Some(wire_entry(entry)) })
        }
        _ => return None,
    })
}

/// A page's entries: one that can't be read refuses the page, since a
/// page with a gap in it would read as the whole history.
fn entries_of(entries: Vec<wire::HistoryEntry>) -> Result<Vec<HistoryEntry>> {
    entries.into_iter().map(entry_of).collect()
}

fn entry_of(e: wire::HistoryEntry) -> Result<HistoryEntry> {
    let what = happened_of(e.what.context(NO_HAPPENED)?)?;
    Ok(HistoryEntry { number: e.number, at: e.at, what })
}

fn wire_entry(e: &HistoryEntry) -> wire::HistoryEntry {
    wire::HistoryEntry { number: e.number, at: e.at, what: Some(wire_happened(&e.what)) }
}

fn ended_of(s: wire::EndedSession) -> EndedSession {
    EndedSession { id: s.id, name: s.name, ended: s.ended, entries: s.entries }
}

fn wire_ended(s: &EndedSession) -> wire::EndedSession {
    wire::EndedSession { id: s.id, name: s.name.clone(), ended: s.ended, entries: s.entries }
}
