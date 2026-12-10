//! `restart.state` in format 10: each record without its words,
//! and no time its state began nor its writer.

use serde::Deserialize;
use yori_proto::legacy::{AgentNeeds, AgentState, BuildInfo};

#[derive(Deserialize)]
pub struct Restart {
    pub saved_by: BuildInfo,
    pub screens: Vec<SavedScreen>,
    pub events: Option<super::v15::Carried>,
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
    pub screen: super::v15::SavedImage,
    pub approximate: Option<String>,
    pub command: String,
    pub socket: Option<String>,
    pub agent: SavedRecords,
}

#[derive(Deserialize)]
pub struct SavedRecords {
    pub records: Vec<(String, Record)>,
    pub turn: u64,
}

#[derive(Deserialize)]
pub struct Record {
    pub state: AgentState,
    pub needs: Option<AgentNeeds>,
    pub app: Option<String>,
}

impl From<SavedScreen> for super::v15::SavedScreen {
    fn from(s: SavedScreen) -> super::v15::SavedScreen {
        let records = s
            .agent
            .records
            .into_iter()
            .map(|(id, r)| {
                let r = super::v15::Record {
                    state: r.state,
                    needs: r.needs,
                    app: r.app,
                    title: None,
                    msg: None,
                    progress: None,
                };
                (id, r)
            })
            .collect();
        super::v15::SavedScreen {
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
            // When its state began isn't known: from when it is read.
            agent: super::v15::SavedRecords {
                records,
                turn: s.agent.turn,
                held_from: None,
                writer: None,
                asked_at: None,
                moved: false,
            },
        }
    }
}

impl From<Restart> for super::v15::Restart {
    fn from(r: Restart) -> super::v15::Restart {
        let screens = r.screens.into_iter().map(super::v15::SavedScreen::from).collect();
        super::v15::Restart { saved_by: r.saved_by, screens, events: r.events }
    }
}
