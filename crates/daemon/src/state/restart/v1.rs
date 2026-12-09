//! Format 1 (the first builds with holders): screens saved as redraws.

use serde::Deserialize;
use yori_proto::legacy::BuildInfo;

#[derive(Deserialize)]
pub struct Restart {
    pub saved_by: BuildInfo,
    pub screens: Vec<SavedScreen>,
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
    pub screen: Vec<u8>,
    pub approximate: Option<String>,
}

impl From<Restart> for super::v15::Restart {
    fn from(r: Restart) -> super::v15::Restart {
        let screens = r
            .screens
            .into_iter()
            .map(|s| super::v15::SavedScreen {
                holder: s.holder,
                instance: s.instance,
                terminal: s.terminal,
                name: s.name,
                cols: s.cols,
                rows: s.rows,
                offset: s.offset,
                screen: super::v15::SavedImage::Redraw(s.screen),
                approximate: s.approximate,
                command: "?".into(),
                socket: None,
                agent: Default::default(),
            })
            .collect();
        super::v15::Restart { saved_by: r.saved_by, screens, events: None }
    }
}
