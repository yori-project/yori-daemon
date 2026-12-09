//! `sessions.state` in formats 5 and 6: each session's id
//! and name, no terminals.

use serde::Deserialize;

#[derive(Deserialize)]
pub struct SessionsFile {
    pub sessions: Vec<SessionRecord>,
}

#[derive(Deserialize)]
pub struct SessionRecord {
    pub id: u64,
    pub name: String,
}

impl From<SessionsFile> for super::v15_sessions::SessionsFile {
    fn from(f: SessionsFile) -> super::v15_sessions::SessionsFile {
        let sessions = f
            .sessions
            .into_iter()
            .map(|s| super::v15_sessions::SessionRecord { id: s.id, name: s.name, terminals: Vec::new() })
            .collect();
        super::v15_sessions::SessionsFile { sessions }
    }
}
