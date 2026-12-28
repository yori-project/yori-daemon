//! What an Owner of the machine changes in one step (`file-ops`): an empty
//! file or a folder made, an entry renamed, a file or a folder removed.

use super::guard::Protected;
use super::remove_tree::remove_tree;
use super::target::{Target, flush_folder, is_folder, named_entry, open_folder, told_path};
use super::{NEW_FILE_MODE, info, io_error, real};
use anyhow::{Result, bail};
use rustix::fs::{self, AtFlags, Mode, OFlags};
use rustix::io::Errno;
use std::ffi::OsString;
use std::fs::File;
use std::io::ErrorKind;
use std::os::fd::OwnedFd;
use std::path::{Component, Path, PathBuf};
use yori_proto::FileInfo;

/// The modes a file and a folder made here get, less the daemon's umask.
const EMPTY_FILE: Mode = Mode::from_raw_mode(NEW_FILE_MODE as fs::RawMode);
const NEW_FOLDER: Mode = Mode::from_raw_mode(0o755);

/// Something already exists at `path`.
#[derive(Debug)]
pub struct AlreadyExists {
    pub path: PathBuf,
}

impl std::fmt::Display for AlreadyExists {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} already exists", self.path.display())
    }
}

impl std::error::Error for AlreadyExists {}

/// The folder at `path` isn't empty, and only an empty one was to go.
#[derive(Debug)]
pub struct NotEmpty {
    pub path: PathBuf,
}

impl std::fmt::Display for NotEmpty {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} isn't empty", self.path.display())
    }
}

impl std::error::Error for NotEmpty {}

/// Create an empty file at `path` (resolved against `home`), refused with
/// [`AlreadyExists`] if anything is there, a dangling symlink too.
pub fn create_file(path: &str, home: &Path) -> Result<FileInfo> {
    let target = Target::named(path, home)?;
    target.told()?;
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let made = fs::openat(&*target.folder, &target.name, flags, EMPTY_FILE);
    let file = File::from(made.map_err(|e| making_error(e, &target.path))?);
    target.flush_folder();
    let meta = file.metadata().map_err(|e| io_error(e, &target.path))?;
    Ok(info(&target.path, &meta))
}

/// Create a folder at `path` (resolved against `home`): its path as
/// resolved. Refused with [`AlreadyExists`] if anything is there.
pub fn create_folder(path: &str, home: &Path) -> Result<String> {
    let target = Target::named(path, home)?;
    let told = target.told()?;
    fs::mkdirat(&*target.folder, &target.name, NEW_FOLDER).map_err(|e| making_error(e, &target.path))?;
    target.flush_folder();
    Ok(told)
}

/// Create a folder at `path` (resolved against `home`) and every folder
/// missing above it: its path as resolved. A folder already there is as
/// good as made; anything else there is refused with [`AlreadyExists`].
pub fn create_folder_and_parents(path: &str, home: &Path) -> Result<String> {
    let resolved = named_entry(path, home)?;
    let (mut path, missing) = existing_part(&resolved)?;
    let told = told_path(&missing.iter().fold(path.clone(), |path, name| path.join(name)))?;
    let mut folder = open_folder(&path).map_err(|e| match path.is_dir() {
        true => e,
        false => AlreadyExists { path: path.clone() }.into(),
    })?;
    for name in missing {
        path.push(&name);
        folder = make_and_open(&folder, &name, &path)?;
    }
    Ok(told)
}

/// The part of `path` that exists, every symlink followed, and the names
/// missing below it.
fn existing_part(path: &Path) -> Result<(PathBuf, Vec<OsString>)> {
    let mut missing = Vec::new();
    for part in path.ancestors() {
        match std::fs::metadata(part) {
            Ok(_) => {
                missing.reverse();
                return Ok((real(part)?, missing));
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(io_error(e, part)),
        }
        match part.components().next_back() {
            Some(Component::Normal(name)) => missing.push(name.to_owned()),
            _ => bail!("{} goes back up from a folder that isn't there", path.display()),
        }
    }
    bail!("{} is in no folder", path.display())
}

/// Make the folder `name` in `parent`, unless another did meanwhile, and
/// open it as itself: something else under that name is refused.
fn make_and_open(parent: &OwnedFd, name: &OsString, path: &Path) -> Result<OwnedFd> {
    match fs::mkdirat(parent, name, NEW_FOLDER) {
        Ok(()) => flush_folder(parent),
        Err(Errno::EXIST) => {}
        Err(e) => return Err(io_error(e.into(), path)),
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    fs::openat(parent, name, flags, Mode::empty()).map_err(|e| match e {
        Errno::NOTDIR | Errno::LOOP => AlreadyExists { path: path.to_path_buf() }.into(),
        e => io_error(e.into(), path),
    })
}

/// Rename or move `from` to `to` (each resolved against `home`): `to` as
/// resolved. A symlink is renamed itself, and nothing at `to` is replaced
/// ([`AlreadyExists`]).
pub fn rename_path(from: &str, to: &str, home: &Path) -> Result<String> {
    let (from, to) = (Target::named(from, home)?, Target::named(to, home)?);
    let told = to.told()?;
    from.rename_to_free(&to)?;
    from.flush_folder();
    to.flush_folder();
    Ok(told)
}

/// Whose homes a delete never removes, nor any folder they are in.
pub struct Homes {
    /// The user's, where relative paths start.
    pub user: PathBuf,
    /// The daemon's own (`YORI_HOME`), if it has one.
    pub daemon: Option<PathBuf>,
}

/// Delete the entry at `path` for good: a file, a symlink (never what it
/// leads to), or a folder, which must be empty ([`NotEmpty`]) unless it is
/// deleted with everything in it (`recursive`). A home, or a folder one is
/// in, is refused before anything is touched.
pub fn delete_path(path: &str, homes: &Homes, recursive: bool) -> Result<()> {
    let target = Target::named(path, &homes.user)?;
    let there = target.stat()?;
    let protected = Protected::holding(std::iter::once(homes.user.as_path()).chain(homes.daemon.as_deref()));
    protected.refuse(&target.path, (&there).into())?;
    match (is_folder(&there), recursive) {
        (true, true) => remove_tree(&target, &protected)?,
        (true, false) => remove_entry(&target, AtFlags::REMOVEDIR)?,
        (false, _) => remove_entry(&target, AtFlags::empty())?,
    }
    target.flush_folder();
    Ok(())
}

fn remove_entry(target: &Target, how: AtFlags) -> Result<()> {
    fs::unlinkat(&*target.folder, &target.name, how).map_err(|e| match e {
        Errno::NOTEMPTY | Errno::EXIST => NotEmpty { path: target.path.clone() }.into(),
        e => io_error(e.into(), &target.path),
    })
}

fn making_error(e: Errno, path: &Path) -> anyhow::Error {
    match e {
        Errno::EXIST => AlreadyExists { path: path.to_path_buf() }.into(),
        e => io_error(e.into(), path),
    }
}

#[cfg(test)]
mod tests;
