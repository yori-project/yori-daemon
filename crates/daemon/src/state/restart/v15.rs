//! `restart.state` in formats 13 to 15, the last before the file's
//! major: 0.1.1's, frozen. Every older format is read into these, and
//! these into the daemon's own types in one place.

use serde::{Deserialize, Serialize};
use yori_proto::legacy::{AgentNeeds, AgentState, BuildInfo};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Restart {
    pub saved_by: BuildInfo,
    pub screens: Vec<SavedScreen>,
    pub events: Option<Carried>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Carried {
    pub epoch: u64,
    pub seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedScreen {
    pub holder: String,
    pub instance: u64,
    pub terminal: u64,
    pub name: String,
    pub cols: u16,
    pub rows: u16,
    pub offset: u64,
    pub screen: SavedImage,
    pub approximate: Option<String>,
    pub command: String,
    pub socket: Option<String>,
    pub agent: SavedRecords,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedImage {
    Snapshot { format: u16, ghostty: String, bytes: Vec<u8> },
    Redraw(Vec<u8>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRecords {
    pub records: Vec<(String, Record)>,
    pub turn: u64,
    pub held_from: Option<u64>,
    pub writer: Option<Writer>,
    pub asked_at: Option<u64>,
    pub moved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub state: AgentState,
    pub needs: Option<AgentNeeds>,
    pub app: Option<String>,
    pub title: Option<String>,
    pub msg: Option<String>,
    pub progress: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Writer {
    pub pid: u32,
    pub started: Option<u64>,
}

impl From<Restart> for super::Restart {
    fn from(r: Restart) -> super::Restart {
        super::Restart {
            saved_by: super::SavedBy { release: r.saved_by.version, build: r.saved_by.build },
            screens: r.screens.into_iter().map(super::SavedScreen::from).collect(),
            events: r.events.map(|c| super::Carried { epoch: c.epoch, seq: c.seq }),
            forwards: Vec::new(),
        }
    }
}

impl From<SavedScreen> for super::SavedScreen {
    fn from(s: SavedScreen) -> super::SavedScreen {
        super::SavedScreen {
            holder: s.holder,
            instance: s.instance,
            terminal: s.terminal,
            name: s.name,
            cols: s.cols,
            rows: s.rows,
            offset: s.offset,
            screen: s.screen.into(),
            approximate: s.approximate,
            command: s.command,
            socket: s.socket.map(std::path::PathBuf::from),
            agent: s.agent.into(),
        }
    }
}

impl From<SavedImage> for super::SavedImage {
    fn from(image: SavedImage) -> super::SavedImage {
        match image {
            SavedImage::Snapshot { format, ghostty, bytes } => super::SavedImage::Snapshot { format, ghostty, bytes },
            SavedImage::Redraw(redraw) => super::SavedImage::Redraw(redraw),
        }
    }
}

impl From<SavedRecords> for crate::agent::SavedRecords {
    fn from(a: SavedRecords) -> crate::agent::SavedRecords {
        crate::agent::SavedRecords {
            records: a.records.into_iter().map(|(id, r)| (id, r.into())).collect(),
            turn: a.turn,
            held_from: a.held_from,
            writer: a.writer.map(|w| crate::agent::Writer { pid: w.pid, started: w.started }),
            asked_at: a.asked_at,
            moved: a.moved,
        }
    }
}

impl From<Record> for crate::agent::Record {
    fn from(r: Record) -> crate::agent::Record {
        crate::agent::Record {
            state: r.state.into(),
            needs: r.needs.map(Into::into),
            app: r.app,
            title: r.title,
            msg: r.msg,
            progress: r.progress,
        }
    }
}
