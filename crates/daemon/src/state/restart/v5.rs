//! Formats 2 to 5: no events carried.

use serde::Deserialize;
use yori_proto::legacy::BuildInfo;

#[derive(Deserialize)]
pub struct Restart {
    pub saved_by: BuildInfo,
    pub screens: Vec<super::v9::SavedScreen>,
}

impl From<Restart> for super::v15::Restart {
    fn from(r: Restart) -> super::v15::Restart {
        let screens = r.screens.into_iter().map(super::v15::SavedScreen::from).collect();
        super::v15::Restart { saved_by: r.saved_by, screens, events: None }
    }
}
