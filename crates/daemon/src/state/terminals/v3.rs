//! `terminals.state` in format 3: records without their Yori session.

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
    pub session: Option<super::v15_terminals::Session>,
    pub cgroup: Option<String>,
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
                program_session: r.session,
                cgroup: r.cgroup,
                session: None,
                seen: Vec::new(),
                turns: 0,
                conversation: None,
            })
            .collect();
        super::v15_terminals::Terminals { records }
    }
}
