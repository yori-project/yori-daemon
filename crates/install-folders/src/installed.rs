//! What an install puts in its install folder, which decides where that
//! folder is in a real install.

use crate::INSTALL_FOLDER_DEFAULT;
use std::path::{Path, PathBuf};

/// Where macOS keeps the apps of everyone who uses the machine.
const EVERYONES_APPLICATIONS: &str = "/Applications";

/// Where macOS keeps one person's apps, under their home.
const OWN_APPLICATIONS: &str = "Applications";

/// What goes in the install folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Installed {
    /// The `yori` binary, and on Linux the app's beside it.
    Binary,
    /// `Yori.app` with its own `yori` inside, as the disk image holds it.
    App,
}

impl Installed {
    /// The real install folders of the person whose home is `home`.
    pub(crate) fn real_folders(self, home: &Path) -> Vec<PathBuf> {
        match self {
            Installed::Binary => vec![home.join(INSTALL_FOLDER_DEFAULT)],
            Installed::App => vec![PathBuf::from(EVERYONES_APPLICATIONS), home.join(OWN_APPLICATIONS)],
        }
    }

    /// Those folders, as a refusal says them.
    pub(crate) fn real_folders_shown(self) -> String {
        match self {
            Installed::Binary => format!("~/{INSTALL_FOLDER_DEFAULT}"),
            Installed::App => format!("{EVERYONES_APPLICATIONS} or ~/{OWN_APPLICATIONS}"),
        }
    }
}
