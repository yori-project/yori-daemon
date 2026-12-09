//! `terminals.state` in format 4 (the first sessions builds): each record
//! held its whole session; format 5 keeps the sessions in `sessions.state`.

use serde::Deserialize;

#[derive(Deserialize)]
pub struct Terminals {
    pub records: Vec<TerminalRecord>,
}

#[derive(Deserialize)]
pub struct TerminalRecord {
    pub socket: Option<String>,
    pub instance: u64,
    pub terminal: u64,
    pub name: String,
    pub token: String,
    pub program_session: Option<super::v15_terminals::Session>,
    pub cgroup: Option<String>,
    pub session: Option<InSession>,
}

#[derive(Deserialize)]
pub struct InSession {
    pub id: u64,
    pub name: String,
    // Read (fields are positional), and dropped: names are set once now.
    #[allow(dead_code)]
    pub named: bool,
    #[allow(dead_code)]
    pub base: String,
    pub number: u32,
    pub terminal: Option<String>,
}

/// The records in format 5 (each terminal given an id of its own, which
/// format 4 didn't have), and the sessions they held, each once, in the
/// order they first came. (Format 4 sessions' ids were counts; they
/// stay as they are, still unique on the machine.)
pub fn migrate(t: Terminals) -> (super::v15_terminals::Terminals, Vec<super::SessionRecord>) {
    let mut sessions: Vec<super::SessionRecord> = Vec::new();
    let records = t
        .records
        .into_iter()
        .map(|r| {
            let session = r.session.map(|s| {
                if !sessions.iter().any(|k| k.id == s.id) {
                    sessions.push(super::SessionRecord { id: s.id, name: s.name, terminals: Vec::new() });
                }
                let id = crate::session::random_id();
                super::v15_terminals::InSession { session: s.id, id, number: s.number, name: s.terminal }
            });
            super::v15_terminals::TerminalRecord {
                socket: r.socket,
                instance: r.instance,
                terminal: r.terminal,
                name: r.name,
                token: r.token,
                program_session: r.program_session,
                cgroup: r.cgroup,
                session,
                seen: Vec::new(),
                turns: 0,
                conversation: None,
            }
        })
        .collect();
    (super::v15_terminals::Terminals { records }, sessions)
}
