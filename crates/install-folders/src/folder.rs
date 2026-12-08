//! A folder of the program asking, as data: what it is called in a
//! refusal, what it was set to, how an empty value is taken, whether a
//! trial must name it, and where it is when nothing names it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// What a variable was set to, read raw: nothing taken from elsewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Given {
    Unset,
    /// Set to the empty string.
    Empty,
    Set(PathBuf),
}

impl Given {
    /// What `value` (a variable's, as `std::env::var_os` reads it) gives.
    pub fn of(value: Option<OsString>) -> Given {
        match value {
            None => Given::Unset,
            Some(empty) if empty.is_empty() => Given::Empty,
            Some(set) => Given::Set(PathBuf::from(set)),
        }
    }

    /// The folder named, when it is an absolute one: what a default under
    /// a variable is taken from, and the home a trial is compared with.
    pub(crate) fn absolute(&self) -> Option<&Path> {
        match self {
            Given::Set(path) if path.is_absolute() => Some(path),
            _ => None,
        }
    }
}

/// How a program takes one of its variables set but empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhenEmpty {
    /// As unset: the XDG convention, which the app follows.
    Unset,
    /// Refused: `yori` takes `YORI_HOME` literally, and an empty one is
    /// no folder.
    Refused,
}

/// Whether a trial install must name the folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InATrial {
    /// Refused unless it is given: its default may be the person's real one.
    MustBeNamed,
    /// Checked only when it is given: an install doesn't write it.
    CheckedWhenGiven,
}

/// Where a folder is when nothing names it, the person's real one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RealDefault {
    /// This path under a home: `.local/bin`.
    UnderHome(&'static str),
    /// `below` under the folder `variable` names when it is set to an
    /// absolute folder (`$XDG_STATE_HOME/yori`), and `or_under_home` under
    /// a home (`.local/state/yori`) whether it is or not: the program
    /// started where the variable isn't set uses that one.
    UnderVariable { variable: Given, below: &'static str, or_under_home: &'static str },
}

impl RealDefault {
    /// The default under `home`, where it is when no variable moves it.
    pub(crate) fn under(&self, home: &Path) -> PathBuf {
        match self {
            RealDefault::UnderHome(path) => home.join(path),
            RealDefault::UnderVariable { or_under_home, .. } => home.join(or_under_home),
        }
    }

    /// Where a variable puts it, whatever the home.
    pub(crate) fn moved(&self) -> Option<PathBuf> {
        match self {
            RealDefault::UnderHome(_) => None,
            RealDefault::UnderVariable { variable, below, .. } => variable.absolute().map(|at| at.join(below)),
        }
    }
}

/// One folder of the program asking, other than its install folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// Its name in a refusal: the variable that sets it (`YORI_HOME`).
    pub name: &'static str,
    pub given: Given,
    pub when_empty: WhenEmpty,
    pub in_a_trial: InATrial,
    pub default: RealDefault,
    /// Said after the folders a trial must name, when this is among them:
    /// another way the person sets it (`` (`just apps_dir=<folder>` sets
    /// YORI_APPS_DIR)``).
    pub how_to_set: Option<&'static str>,
}

impl Folder {
    /// The folder it names, as the program takes an empty value.
    pub(crate) fn named(&self) -> Option<&Path> {
        match &self.given {
            Given::Set(path) => Some(path),
            Given::Unset | Given::Empty => None,
        }
    }
}
