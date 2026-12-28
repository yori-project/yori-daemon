//! When an install is a trial: one definition, so `yori`'s check and the
//! app's can't disagree.

use crate::YORI_HOME_DEFAULT;
use crate::folder::Given;
use crate::homes::{At, Homes};
use crate::installed::Installed;
use crate::location::Located;
use std::fmt;
use std::path::PathBuf;

/// Why an install is a trial.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reason {
    HomeNotAbsolute,
    HomeNotYours { home: PathBuf, real: PathBuf },
    InstallFolderMoved { folder: PathBuf, installed: Installed },
    YoriHomeMoved(PathBuf),
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reason::HomeNotAbsolute => write!(f, "HOME isn't set to an absolute folder"),
            Reason::HomeNotYours { home, real } => {
                write!(f, "HOME is {}, not your home {}", home.display(), real.display())
            }
            Reason::InstallFolderMoved { folder, installed } => {
                write!(f, "the install folder is {}, not {}", folder.display(), installed.real_folders_shown())
            }
            Reason::YoriHomeMoved(folder) => write!(f, "YORI_HOME is {}, not ~/{YORI_HOME_DEFAULT}", folder.display()),
        }
    }
}

/// Every reason the install is a trial, in the order they are said; none
/// for a real install. `yori_home` set but empty isn't a reason: `yori`
/// refuses it before asking, and the app takes it as unset.
pub(crate) fn reasons(homes: &Homes, installed: Installed, install_folder: &At, yori_home: &Given) -> Vec<Reason> {
    let mut reasons = Vec::new();
    match (homes.home(), homes.apart()) {
        (None, _) => reasons.push(Reason::HomeNotAbsolute),
        (Some(_), Some((home, real))) => {
            reasons.push(Reason::HomeNotYours { home: home.path.clone(), real: real.path.clone() });
        }
        (Some(_), None) => {}
    }
    if !is_real_install_folder(homes, installed, &install_folder.located) {
        reasons.push(Reason::InstallFolderMoved { folder: install_folder.path.clone(), installed });
    }
    if let Given::Set(yori_home) = yori_home
        && !(yori_home.is_absolute() && is_under_home(homes, &Located::of(yori_home), YORI_HOME_DEFAULT))
    {
        reasons.push(Reason::YoriHomeMoved(yori_home.clone()));
    }
    reasons
}

/// `folder` is where `installed` goes in a real install, under `HOME`.
fn is_real_install_folder(homes: &Homes, installed: Installed, folder: &Located) -> bool {
    homes
        .home()
        .is_some_and(|home| installed.real_folders(&home.path).iter().any(|real| folder.is_same(&Located::of(real))))
}

/// `folder` is `HOME/default`.
fn is_under_home(homes: &Homes, folder: &Located, default: &str) -> bool {
    homes.home().is_some_and(|home| folder.is_same(&Located::of(&home.path.join(default))))
}
