//! `sessions.state` in format 15, the last before the file's major:
//! 0.1.1's, frozen. Every older format is read into these, and these into
//! the daemon's own types in one place.

use serde::{Deserialize, Serialize};
use yori_proto::legacy::conversation::Conversation;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionsFile {
    pub sessions: Vec<SessionRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: u64,
    pub name: String,
    pub terminals: Vec<TerminalEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalEntry {
    pub id: u64,
    pub number: u32,
    pub name: Option<String>,
    pub command: String,
    pub keep: bool,
    pub folder: Option<String>,
    pub ended: Option<ExitedEntry>,
    pub pending: bool,
    pub started_by: Option<Starter>,
    pub started_name: Option<String>,
    pub parent: Option<u64>,
    pub outlive: bool,
    pub conversation: Option<Conversation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitedEntry {
    pub code: Option<u32>,
    pub order: u64,
    pub cols: u16,
    pub rows: u16,
    pub approximate: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Starter {
    ThisMachine,
    Key([u8; 32]),
}

impl From<SessionsFile> for super::SessionsFile {
    fn from(f: SessionsFile) -> super::SessionsFile {
        let session = |s: SessionRecord| super::SessionRecord {
            id: s.id,
            name: s.name,
            terminals: s.terminals.into_iter().map(super::TerminalEntry::from).collect(),
        };
        super::SessionsFile { sessions: f.sessions.into_iter().map(session).collect() }
    }
}

impl From<TerminalEntry> for super::TerminalEntry {
    fn from(t: TerminalEntry) -> super::TerminalEntry {
        super::TerminalEntry {
            id: t.id,
            number: t.number,
            name: t.name,
            command: t.command,
            keep: t.keep,
            folder: t.folder,
            ended: t.ended.map(|e| super::ExitedEntry {
                code: e.code,
                order: e.order,
                cols: e.cols,
                rows: e.rows,
                approximate: e.approximate,
                ended_by: None,
            }),
            pending: t.pending,
            started_by: t.started_by.map_or(crate::grant::RecordedStarter::Unnamed, |starter| {
                crate::grant::RecordedStarter::Named(match starter {
                    Starter::ThisMachine => crate::grant::Starter::ThisMachine,
                    Starter::Key(key) => crate::grant::Starter::Key(key),
                })
            }),
            token_hash: None,
            started_name: t.started_name,
            parent: t.parent,
            outlive: t.outlive,
            conversation: t.conversation.map(|c| yori_proto::Conversation { program: c.program, id: c.id }),
            mic_ready: false,
        }
    }
}
