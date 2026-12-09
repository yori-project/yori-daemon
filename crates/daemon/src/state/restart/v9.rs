//! `restart.state` in formats 6 to 9 (and each screen in 2 to 9): no
//! status records.

use serde::Deserialize;
use yori_proto::legacy::BuildInfo;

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
}

impl From<SavedScreen> for super::v15::SavedScreen {
    fn from(s: SavedScreen) -> super::v15::SavedScreen {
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
            agent: Default::default(),
        }
    }
}

impl From<Restart> for super::v15::Restart {
    fn from(r: Restart) -> super::v15::Restart {
        let screens = r.screens.into_iter().map(super::v15::SavedScreen::from).collect();
        super::v15::Restart { saved_by: r.saved_by, screens, events: r.events }
    }
}
