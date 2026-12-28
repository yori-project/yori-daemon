//! The step that links `yori` for other terminal apps: offered in Settings
//! only (`asks = false`), never on the setup screen.
//!
//! Picks the first writable directory under the person's home already on their
//! `PATH` (skipping `YORI_HOME/bin`). If there is none, links into
//! `~/.local/bin/yori` and reports the shell line to add with
//! [`Reason::AddToPath`]. Never edits any shell startup file, and never
//! replaces a file or link that isn't Yori's.

use crate::guard;
use crate::{Environment, Item, PartKey, PartSpec, Parts, Presence, Reason, Step};
use std::io;
use std::path::{Path, PathBuf};

pub const ID: &str = "command";
pub const REVISION: u32 = 1;
pub const TITLE: &str = "Use yori in other terminals";
pub const LINE: &str = "Link yori on your PATH so it works outside Yori.";

const ITEM_ID: &str = "yori";
const ITEM_NAME: &str = "yori";
const LINK_PART: &str = "link";
const PATH_PART: &str = "path";
const FALLBACK_DIR: &str = ".local/bin";
const FALLBACK_PATH_LINE: &str = "export PATH=\"$HOME/.local/bin:$PATH\"";

/// Where to link `yori`, and which `yori` (`YORI_HOME/bin/yori`) it points to.
#[derive(Debug, Clone)]
pub struct Place {
    home: PathBuf,
    yori: PathBuf,
    environment: Environment,
    /// Tests never change files outside this folder.
    inside: Option<PathBuf>,
}

impl Place {
    /// The person's real home. Refused for a scratch or preview home, and for
    /// a `yori` inside a build tree.
    pub fn real(yori: &Path, environment: Environment) -> io::Result<Place> {
        let home = guard::real()?;
        if !guard::stable(yori) {
            return Err(io::Error::other(format!("{} isn't an installed yori", yori.display())));
        }
        Ok(Place { home, yori: yori.to_path_buf(), environment, inside: None })
    }

    /// A stand-in home, for tests: nothing outside it is changed.
    pub fn stand_in(home: &Path, yori: &Path, environment: Environment) -> io::Result<Place> {
        if !yori.is_absolute() {
            return Err(io::Error::other("yori's path isn't absolute"));
        }
        let home = home.canonicalize()?;
        Ok(Place { inside: Some(home.clone()), home, yori: yori.to_path_buf(), environment })
    }
}

/// The `command` setup step at one place.
#[derive(Debug)]
pub struct Command {
    place: Place,
}

impl Command {
    pub fn at(place: Place) -> Command {
        Command { place }
    }

    /// The directory where the link goes, and whether it is already on `PATH`.
    fn target_dir(&self) -> (PathBuf, bool) {
        if let Some(dir) = self.writable_dir_on_path() {
            return (dir, true);
        }
        (self.place.home.join(FALLBACK_DIR), false)
    }

    fn writable_dir_on_path(&self) -> Option<PathBuf> {
        let path = self.place.environment.get("PATH")?;
        let own_bin = self.place.yori.parent().and_then(|dir| dir.canonicalize().ok());
        let home_real = self.place.home.canonicalize().unwrap_or_else(|_| self.place.home.clone());
        for dir in std::env::split_paths(path) {
            if !dir.is_absolute() || !dir.is_dir() {
                continue;
            }
            let Ok(real) = dir.canonicalize() else { continue };
            if !real.starts_with(&home_real) {
                continue;
            }
            if own_bin.as_ref().is_some_and(|bin| bin == &real) {
                continue;
            }
            if is_writable_dir(&real) {
                return Some(real);
            }
        }
        None
    }

    fn is_our_link(&self, path: &Path) -> bool {
        let Ok(target) = std::fs::read_link(path) else { return false };
        if target == self.place.yori {
            return true;
        }
        let resolved =
            if target.is_relative() { path.parent().map_or(target.clone(), |dir| dir.join(&target)) } else { target };
        match (resolved.canonicalize(), self.place.yori.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    }

    fn check_inside(&self, path: &Path) -> Result<(), Reason> {
        let Some(root) = &self.place.inside else { return Ok(()) };
        let parent = path.parent().ok_or(Reason::NotWritable)?;
        let anchor = existing_ancestor(parent).ok_or(Reason::NotWritable)?;
        let real = anchor.canonicalize().map_err(|_| Reason::NotWritable)?;
        if real.starts_with(root) { Ok(()) } else { Err(Reason::NotWritable) }
    }
}

impl Step for Command {
    fn items(&self) -> Vec<Item> {
        let (dir, on_path) = self.target_dir();
        let mut parts = vec![PartSpec {
            key: PartKey { item: ITEM_ID.into(), part: LINK_PART.into(), file: dir.join("yori") },
            since: 1,
        }];
        if !on_path {
            parts.push(PartSpec { key: PartKey { item: ITEM_ID.into(), part: PATH_PART.into(), file: dir }, since: 1 });
        }
        vec![Item { id: ITEM_ID.into(), name: ITEM_NAME.into(), parts }]
    }

    fn adds(&self, key: &PartKey) -> Result<String, Reason> {
        if key.item != ITEM_ID {
            return Err(Reason::Unreadable);
        }
        if key.part == PATH_PART {
            return Err(Reason::AddToPath(FALLBACK_PATH_LINE.into()));
        }
        match std::fs::symlink_metadata(&key.file) {
            Ok(meta) if meta.file_type().is_symlink() && self.is_our_link(&key.file) => {}
            Ok(_) => return Err(Reason::Foreign),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(Reason::Unreadable),
        }
        Ok(format!("{} -> {}", key.file.display(), self.place.yori.display()))
    }
}

impl Parts for Command {
    fn knows(&self, key: &PartKey) -> bool {
        key.item == ITEM_ID && matches!(key.part.as_str(), LINK_PART | PATH_PART)
    }

    fn look(&self, key: &PartKey) -> Result<Presence, Reason> {
        if key.part == PATH_PART {
            return Ok(Presence::Absent);
        }
        match std::fs::symlink_metadata(&key.file) {
            Ok(meta) if meta.file_type().is_symlink() && self.is_our_link(&key.file) => Ok(Presence::Ours),
            Ok(_) => Ok(Presence::Absent),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Presence::Absent),
            Err(_) => Err(Reason::Unreadable),
        }
    }

    fn write(&self, key: &PartKey, _revision: u32) -> Result<(), Reason> {
        if key.part == PATH_PART {
            return Err(Reason::AddToPath(FALLBACK_PATH_LINE.into()));
        }
        self.check_inside(&key.file)?;
        if link_already_current(self, &key.file)? {
            return Ok(());
        }
        let parent = key.file.parent().ok_or(Reason::NotWritable)?;
        std::fs::create_dir_all(parent).map_err(|_| Reason::NotWritable)?;
        replace_symlink(&self.place.yori, &key.file)
    }

    fn take_out(&self, key: &PartKey) -> Result<(), Reason> {
        if key.part == PATH_PART {
            return Ok(());
        }
        self.check_inside(&key.file)?;
        match std::fs::symlink_metadata(&key.file) {
            Ok(meta) if meta.file_type().is_symlink() && self.is_our_link(&key.file) => {
                std::fs::remove_file(&key.file).map_err(|_| Reason::NotWritable)
            }
            Ok(_) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(Reason::Unreadable),
        }
    }
}

fn link_already_current(cmd: &Command, path: &Path) -> Result<bool, Reason> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() && cmd.is_our_link(path) => {
            Ok(std::fs::read_link(path).is_ok_and(|target| target == cmd.place.yori))
        }
        Ok(_) => Err(Reason::Foreign),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(Reason::Unreadable),
    }
}

fn existing_ancestor(path: &Path) -> Option<&Path> {
    path.ancestors().find(|dir| dir.exists())
}

#[cfg(unix)]
fn is_writable_dir(dir: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt as _;
    let Ok(cpath) = CString::new(dir.as_os_str().as_bytes()) else { return false };
    // SAFETY: `cpath` is a NUL-terminated path string valid for the call.
    unsafe { libc::access(cpath.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
}

#[cfg(not(unix))]
fn is_writable_dir(_dir: &Path) -> bool {
    false
}

#[cfg(unix)]
fn replace_symlink(target: &Path, link: &Path) -> Result<(), Reason> {
    use std::os::unix::fs::symlink;
    let parent = link.parent().ok_or(Reason::NotWritable)?;
    let pid = std::process::id();
    for attempt in 0..64u32 {
        let staging = parent.join(format!(".yori-link-{pid}-{attempt}"));
        match symlink(target, &staging) {
            Ok(()) => {
                if let Err(err) = std::fs::rename(&staging, link) {
                    let _ = std::fs::remove_file(&staging);
                    let _ = err;
                    return Err(Reason::NotWritable);
                }
                return Ok(());
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(Reason::NotWritable),
        }
    }
    Err(Reason::NotWritable)
}

#[cfg(not(unix))]
fn replace_symlink(_target: &Path, _link: &Path) -> Result<(), Reason> {
    Err(Reason::NotWritable)
}

#[cfg(test)]
mod tests;
