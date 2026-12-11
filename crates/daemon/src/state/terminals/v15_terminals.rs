//! `terminals.state` in formats 14 and 15, the last before the file's
//! major: 0.1.1's, frozen. Every older format is read into these, and
//! these into the daemon's own types in one place.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use yori_proto::legacy::conversation::Conversation;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Terminals {
    pub records: Vec<TerminalRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalRecord {
    pub socket: Option<String>,
    pub instance: u64,
    pub terminal: u64,
    pub name: String,
    pub token: String,
    pub program_session: Option<Session>,
    pub cgroup: Option<String>,
    pub session: Option<InSession>,
    pub seen: Vec<(Seer, u64)>,
    pub turns: u64,
    pub conversation: Option<Conversation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub id: u32,
    pub started: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InSession {
    pub session: u64,
    pub id: u64,
    pub number: u32,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Seer {
    Owners,
    Key([u8; 32]),
}

impl From<Terminals> for super::Terminals {
    fn from(t: Terminals) -> super::Terminals {
        let records = t.records.into_iter().map(super::TerminalRecord::from).collect();
        super::Terminals { records, ..Default::default() }
    }
}

impl From<TerminalRecord> for super::TerminalRecord {
    fn from(r: TerminalRecord) -> super::TerminalRecord {
        super::TerminalRecord {
            socket: r.socket.map(std::path::PathBuf::from),
            instance: r.instance,
            terminal: r.terminal,
            name: r.name,
            token: r.token,
            program_session: r.program_session.map(|s| crate::holder::sweep::Session { id: s.id, started: s.started }),
            cgroup: r.cgroup.map(std::path::PathBuf::from),
            session: r.session.map(|s| super::InSession {
                session: s.session,
                id: s.id,
                number: s.number,
                name: s.name,
            }),
            seen: highest_each(r.seen),
            turns: r.turns,
            conversation: r.conversation.map(|c| yori_proto::Conversation { program: c.program, id: c.id }),
            holder_major: super::LEGACY_MAJOR,
            // Legacy kept none: given as its terminal is adopted.
            starter: crate::grant::RecordedStarter::Unnamed,
            ending_by: None,
        }
    }
}

/// The highest turn each person has seen, one entry each. Legacy kept a
/// list, which might name a person twice; the file major keeps one turn
/// for this machine's owners and one for each member's key.
fn highest_each(seen: Vec<(Seer, u64)>) -> Vec<(super::Seer, u64)> {
    let mut highest = BTreeMap::new();
    for (seer, turn) in seen {
        let kept = highest.entry(super::Seer::from(seer)).or_insert(turn);
        *kept = (*kept).max(turn);
    }
    highest.into_iter().collect()
}

impl From<Seer> for super::Seer {
    fn from(seer: Seer) -> super::Seer {
        match seer {
            Seer::Owners => super::Seer::Owners,
            Seer::Key(key) => super::Seer::Key(key),
        }
    }
}
