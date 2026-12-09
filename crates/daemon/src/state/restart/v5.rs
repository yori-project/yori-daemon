//! Formats 2 to 5: no events carried.

use serde::Deserialize;
use yori_proto::legacy::BuildInfo;

#[derive(Deserialize)]
pub struct Restart {
    pub saved_by: BuildInfo,
    pub screens: Vec<super::v9::SavedScreen>,
}

impl From<Restart> for super::Restart {
    fn from(r: Restart) -> super::Restart {
        let screens = r.screens.into_iter().map(super::SavedScreen::from).collect();
        super::Restart { saved_by: r.saved_by.into(), screens, events: None }
    }
}
