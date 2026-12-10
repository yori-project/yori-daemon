//! `terminals.state` in formats 5 to 11: records without what each person
//! has seen of the terminal's agent.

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
    pub session: Option<super::v15_terminals::InSession>,
}

impl From<Terminals> for super::v15_terminals::Terminals {
    fn from(t: Terminals) -> super::v15_terminals::Terminals {
        let records = t
            .records
            .into_iter()
            .map(|r| super::v15_terminals::TerminalRecord {
                socket: r.socket,
                instance: r.instance,
                terminal: r.terminal,
                name: r.name,
                token: r.token,
                program_session: r.program_session,
                cgroup: r.cgroup,
                session: r.session,
                seen: Vec::new(),
                turns: 0,
                conversation: None,
            })
            .collect();
        super::v15_terminals::Terminals { records }
    }
}
