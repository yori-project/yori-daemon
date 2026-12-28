//! Whether an install may go ahead, given the program's folders as data.
//! It reads the file system and nothing else: it makes no folder, writes
//! no file and asks no one.

use crate::folder::{Folder, Given, InATrial, WhenEmpty};
use crate::homes::{At, Homes};
use crate::installed::Installed;
use crate::location::Located;
use crate::real_home::owned_by_this_user;
use crate::refusal::{Refusal, Relation, Trial};
use crate::trial::{self, Reason};
use std::path::{Path, PathBuf};

/// What an install is given, as the program asking read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    /// `HOME`, read raw.
    pub home: Given,
    /// The real home ([`crate::real_home::real_home`]), when known.
    pub real_home: Option<PathBuf>,
    /// The folder `yori` (and on Linux the app) goes in, as given.
    pub install_folder: PathBuf,
    /// `YORI_HOME`, read raw: it decides a trial for every program.
    pub yori_home: Given,
    /// The program's other folders, in the order they are checked.
    pub folders: Vec<Folder>,
}

/// Who decides whether the install is real.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    /// The trial definition decides.
    Decide,
    /// The person said the folders given are their real ones (`--real`):
    /// no trial rule, still no relative or empty folder.
    Real,
}

/// What the install is, when it may go ahead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Real,
    Trial,
}

/// Whether `install` may go ahead, and as what; or the first refusal, in
/// this order: a relative or empty folder, a trial that doesn't name a
/// folder it must, a folder at, inside or holding a real one.
pub fn check(install: &Install, asked: Asked) -> Result<Verdict, Refusal> {
    check_installing(Installed::Binary, install, asked)
}

/// [`check`] for `Yori.app` with its own `yori` inside, as the disk image
/// holds it: `install`'s install folder is the one holding the app, which
/// is real when it is `/Applications` or `HOME/Applications`. An app
/// anywhere else (the mounted image, a downloads folder) is told to move
/// there, unless it is a trial by its homes too.
pub fn check_app(install: &Install, asked: Asked) -> Result<Verdict, Refusal> {
    check_installing(Installed::App, install, asked)
}

fn check_installing(installed: Installed, install: &Install, asked: Asked) -> Result<Verdict, Refusal> {
    refuse_relative_or_empty(install)?;
    if asked == Asked::Real {
        refuse_a_default_without_a_home(install)?;
        return Ok(Verdict::Real);
    }
    let homes = Homes::locate(install.home.absolute(), install.real_home.as_deref());
    let install_folder = At::of(&install.install_folder);
    let reasons = trial::reasons(&homes, installed, &install_folder, &install.yori_home);
    if reasons.is_empty() {
        return Ok(Verdict::Real);
    }
    if let [Reason::InstallFolderMoved { folder, installed: Installed::App }] = reasons.as_slice() {
        return Err(Refusal::app_elsewhere(folder));
    }
    refuse_unnamed(install, &homes, &reasons)?;
    let defaults = real_defaults(installed, install, &homes);
    let given = std::iter::once((INSTALL_FOLDER, install_folder))
        .chain(install.folders.iter().filter_map(|f| f.named().map(|path| (f.name, At::of(path)))));
    for (name, folder) in given {
        refuse_at_a_home(&reasons, name, &folder, &homes)?;
        refuse_at_a_default(&reasons, name, &folder, &defaults)?;
    }
    Ok(Verdict::Trial)
}

/// The install folder's name in messages.
const INSTALL_FOLDER: &str = "the install folder";

fn refuse_relative_or_empty(install: &Install) -> Result<(), Refusal> {
    if !install.install_folder.is_absolute() {
        return Err(Refusal::relative(INSTALL_FOLDER, &install.install_folder));
    }
    for folder in &install.folders {
        match (&folder.given, folder.when_empty) {
            (Given::Set(path), _) if !path.is_absolute() => return Err(Refusal::relative(folder.name, path)),
            (Given::Empty, WhenEmpty::Refused) => return Err(Refusal::empty(folder.name)),
            _ => {}
        }
    }
    Ok(())
}

/// A real install puts each folder it writes and isn't given at its
/// default, which is under `HOME` unless a variable moves it.
fn refuse_a_default_without_a_home(install: &Install) -> Result<(), Refusal> {
    let needs_home = install
        .folders
        .iter()
        .any(|f| f.in_a_trial == InATrial::MustBeNamed && f.named().is_none() && f.default.moved().is_none());
    match install.home.absolute() {
        None if needs_home => Err(Refusal::home_not_absolute()),
        _ => Ok(()),
    }
}

/// A trial must name each folder that says so.
fn refuse_unnamed(install: &Install, homes: &Homes, reasons: &[Reason]) -> Result<(), Refusal> {
    let missing: Vec<&Folder> =
        install.folders.iter().filter(|f| f.in_a_trial == InATrial::MustBeNamed && f.named().is_none()).collect();
    let other_than = match missing.as_slice() {
        [] => return Ok(()),
        [one] => one.default.moved().or_else(|| homes.home().map(|home| one.default.under(&home.path))),
        _ => None,
    };
    let names: Vec<&str> = missing.iter().map(|f| f.name).collect();
    let how: String = missing.iter().filter_map(|f| f.how_to_set).collect();
    Err(Refusal::unnamed(reasons, &names, other_than.as_deref(), &how))
}

/// The real home, a folder holding it, or a folder holding `HOME` (or
/// being it, when someone else owns it), which may be someone's real home.
fn refuse_at_a_home(reasons: &[Reason], name: &str, folder: &At, homes: &Homes) -> Result<(), Refusal> {
    let trial = |relation| Trial { reasons, name, folder: &folder.path, relation };
    if let Some(real) = homes.real()
        && let Some(relation) = at_or_holding(&folder.located, &real.located)
    {
        return Err(Refusal::real_home(&trial(relation), &real.path));
    }
    let Some((home, _)) = homes.apart() else { return Ok(()) };
    match at_or_holding(&folder.located, &home.located) {
        Some(Relation::Is) if owned_by_this_user(&home.path) => Ok(()),
        Some(relation) => Err(Refusal::home(&trial(relation))),
        None => Ok(()),
    }
}

/// Whether `folder` is `home` or holds it.
fn at_or_holding(folder: &Located, home: &Located) -> Option<Relation> {
    if folder.is_same(home) {
        Some(Relation::Is)
    } else if folder.holds(home) {
        Some(Relation::Holds)
    } else {
        None
    }
}

/// A real default folder, or one under a `HOME` other than the real home.
fn refuse_at_a_default(reasons: &[Reason], name: &str, folder: &At, defaults: &[DefaultFolder]) -> Result<(), Refusal> {
    let Some(default) = defaults.iter().find(|d| folder.located.is_within(&d.at.located)) else { return Ok(()) };
    let relation = if folder.located.is_same(&default.at.located) { Relation::Is } else { Relation::IsInside };
    let trial = Trial { reasons, name, folder: &folder.path, relation };
    Err(match default.whose {
        Whose::Real => Refusal::real_default(&trial, &default.at.path),
        Whose::Home => Refusal::home_default(&trial, &default.at.path),
    })
}

/// A default folder of the program's.
struct DefaultFolder {
    at: At,
    whose: Whose,
}

/// Which home a default folder is of.
#[derive(Clone, Copy)]
enum Whose {
    /// The real home's, or where a variable puts it.
    Real,
    /// A `HOME` other than the real home's.
    Home,
}

/// Every default folder of the program's: each where a variable puts it
/// and under the real home, then each under `HOME` when it is another.
fn real_defaults(installed: Installed, install: &Install, homes: &Homes) -> Vec<DefaultFolder> {
    let default = |path: PathBuf, whose| DefaultFolder { at: At::of(&path), whose };
    let under = |home: &Path| -> Vec<PathBuf> {
        let folders = install.folders.iter().map(|f| f.default.under(home));
        installed.real_folders(home).into_iter().chain(folders).collect()
    };
    let moved = install.folders.iter().filter_map(|f| f.default.moved());
    let real = homes.real().map(|real| under(&real.path)).unwrap_or_default();
    let mut defaults: Vec<DefaultFolder> = moved.chain(real).map(|path| default(path, Whose::Real)).collect();
    if let Some((home, _)) = homes.apart() {
        defaults.extend(under(&home.path).into_iter().map(|path| default(path, Whose::Home)));
    }
    defaults
}

#[cfg(test)]
mod tests;
