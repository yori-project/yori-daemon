//! `restart.state` in format 11: each terminal's records
//! without the turn it was last asked at.

use serde::Deserialize;
use yori_proto::legacy::BuildInfo;

#[derive(Deserialize)]
pub struct Restart {
    pub saved_by: BuildInfo,
    pub screens: Vec<SavedScreen>,
    pub events: Option<super::Carried>,
}

#[derive(Deserialize)]
pub struct SavedScreen {
    pub holder: String,
    pub instance: u64,
    pub terminal: u64,
    pub name: String,
    pub cols: u16,
    pub rows: u16,
    pub offset: u64,
    pub screen: super::SavedImage,
    pub approximate: Option<String>,
    pub command: String,
    pub socket: Option<String>,
    pub agent: SavedRecords,
}

#[derive(Deserialize)]
pub struct SavedRecords {
    pub records: Vec<(String, crate::agent::Record)>,
    pub turn: u64,
    pub held_from: Option<u64>,
    pub writer: Option<crate::agent::Writer>,
}

impl From<SavedScreen> for super::SavedScreen {
    fn from(s: SavedScreen) -> super::SavedScreen {
        let a = s.agent;
        super::SavedScreen {
            holder: s.holder,
            instance: s.instance,
            terminal: s.terminal,
            name: s.name,
            cols: s.cols,
            rows: s.rows,
            offset: s.offset,
            screen: s.screen,
            approximate: s.approximate,
            command: s.command,
            socket: s.socket,
            agent: crate::agent::SavedRecords {
                records: a.records,
                turn: a.turn,
                held_from: a.held_from,
                writer: a.writer,
                asked_at: None,
                moved: false,
            },
        }
    }
}

impl From<Restart> for super::Restart {
    fn from(r: Restart) -> super::Restart {
        let screens = r.screens.into_iter().map(super::SavedScreen::from).collect();
        super::Restart { saved_by: r.saved_by.into(), screens, events: r.events }
    }
}
