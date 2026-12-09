//! `sessions.state` in format 11: each terminal without
//! its parent.

use serde::Deserialize;

#[derive(Deserialize)]
pub struct SessionsFile {
    pub sessions: Vec<SessionRecord>,
}

#[derive(Deserialize)]
pub struct SessionRecord {
    pub id: u64,
    pub name: String,
    pub terminals: Vec<TerminalEntry>,
}

#[derive(Deserialize)]
pub struct TerminalEntry {
    pub id: u64,
    pub number: u32,
    pub name: Option<String>,
    pub command: String,
    pub keep: bool,
    pub folder: Option<String>,
    pub ended: Option<super::v15_sessions::ExitedEntry>,
    pub pending: bool,
    pub started_by: Option<super::v15_sessions::Starter>,
    pub started_name: Option<String>,
}

impl From<SessionsFile> for super::v15_sessions::SessionsFile {
    fn from(f: SessionsFile) -> super::v15_sessions::SessionsFile {
        let entry = |t: TerminalEntry| super::v15_sessions::TerminalEntry {
            id: t.id,
            number: t.number,
            name: t.name,
            command: t.command,
            keep: t.keep,
            folder: t.folder,
            ended: t.ended,
            pending: t.pending,
            started_by: t.started_by,
            started_name: t.started_name,
            parent: None,
            outlive: false,
            conversation: None,
        };
        let sessions = f
            .sessions
            .into_iter()
            .map(|s| super::v15_sessions::SessionRecord {
                id: s.id,
                name: s.name,
                terminals: s.terminals.into_iter().map(entry).collect(),
            })
            .collect();
        super::v15_sessions::SessionsFile { sessions }
    }
}
