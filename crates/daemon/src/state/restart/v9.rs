//! `restart.state` in formats 6 to 9 (and each screen in 2 to 9): no
//! status records.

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
            screen: s.screen,
            approximate: s.approximate,
            command: s.command,
            socket: s.socket,
            agent: Default::default(),
        }
    }
}

impl From<Restart> for super::Restart {
    fn from(r: Restart) -> super::Restart {
        let screens = r.screens.into_iter().map(super::SavedScreen::from).collect();
        super::Restart { saved_by: r.saved_by.into(), screens, events: r.events }
    }
}
