//! `terminals.state` in formats 12 and 13: records without the agent's
//! conversation each terminal's program runs.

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
    pub program_session: Option<crate::holder::sweep::Session>,
    pub cgroup: Option<String>,
    pub session: Option<super::InSession>,
    pub seen: Vec<(super::Seer, u64)>,
    pub turns: u64,
}

impl From<Terminals> for super::Terminals {
    fn from(t: Terminals) -> super::Terminals {
        let records = t
            .records
            .into_iter()
            .map(|r| super::TerminalRecord {
                socket: r.socket,
                instance: r.instance,
                terminal: r.terminal,
                name: r.name,
                token: r.token,
                program_session: r.program_session,
                cgroup: r.cgroup,
                session: r.session,
                seen: r.seen,
                turns: r.turns,
                conversation: None,
            })
            .collect();
        super::Terminals { records }
    }
}
