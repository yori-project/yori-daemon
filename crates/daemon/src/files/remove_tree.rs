//! Removing a folder and everything in it. The walk is a loop, not a
//! recursion, and holds the same few descriptors however deep the tree is:
//! the folder it is in, and, going back up, the one above. It goes down by
//! name, never through a symlink, and back up by `..`, which must be the
//! very folder it came down from.

use super::guard::Protected;
use super::io_error;
use super::target::{FileId, Target, is_folder};
use anyhow::{Result, bail};
use rustix::fs::{self, AtFlags, Mode, OFlags};
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;
use yori_proto::MAX_PATH;

/// How often one folder found empty, then not, is emptied again: something
/// is still adding to it.
const EMPTIED_AT_MOST: u32 = 100;

/// Remove the folder `target` with everything in it. A folder of
/// `protected` met inside stops it. What vanishes meanwhile is as good as
/// removed, and what is added is removed too.
pub(super) fn remove_tree(target: &Target, protected: &Protected) -> Result<()> {
    let mut walk = Walk { target, protected, levels: Vec::new() };
    let Some(mut here) = walk.enter(&target.folder, target.name.clone())? else { return Ok(()) };
    while let Some(level) = walk.levels.last_mut() {
        if let Some(name) = level.folders.pop() {
            if let Some(inside) = walk.enter(&here, name)? {
                here = inside;
            }
        } else if let Some(above) = walk.leave(&here)? {
            here = above;
        }
    }
    Ok(())
}

/// One folder on the way down to where the walk is.
struct Level {
    name: OsString,
    id: FileId,
    /// The folders in it still to remove.
    folders: Vec<OsString>,
    emptied: u32,
}

struct Walk<'a> {
    target: &'a Target,
    protected: &'a Protected,
    /// From `target` down to the folder the walk is in.
    levels: Vec<Level>,
}

impl Walk<'_> {
    /// Go into the folder `name` of `parent` and empty it of all but
    /// folders. None if it is gone, or was swapped for something else, which
    /// is then removed as itself.
    fn enter(&mut self, parent: &OwnedFd, name: OsString) -> Result<Option<OwnedFd>> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let folder = match fs::openat(parent, &name, flags, Mode::empty()) {
            Ok(folder) => folder,
            Err(Errno::NOENT) => return Ok(None),
            Err(Errno::NOTDIR | Errno::LOOP) => {
                return gone(fs::unlinkat(parent, &name, AtFlags::empty()))
                    .map(|()| None)
                    .map_err(|e| self.error(e, Some(&name)));
            }
            Err(e) => return Err(self.error(e, Some(&name))),
        };
        let id = (&fs::fstat(&folder).map_err(|e| self.error(e, Some(&name)))?).into();
        self.protected.refuse(&self.place(Some(&name)), id)?;
        self.levels.push(Level { name, id, folders: Vec::new(), emptied: 0 });
        self.empty(&folder)?;
        Ok(Some(folder))
    }

    /// Remove `here`, the folder the walk is in, now that its folders are
    /// gone, and go back up: the folder above. None if something was added
    /// to it meanwhile: it was emptied again, and the walk stays.
    fn leave(&mut self, here: &OwnedFd) -> Result<Option<OwnedFd>> {
        let above = self.go_up(here)?;
        let Some(level) = self.levels.last() else { return Ok(None) };
        match gone(fs::unlinkat(&above, &level.name, AtFlags::REMOVEDIR)) {
            Ok(()) => {
                self.levels.pop();
                Ok(Some(above))
            }
            Err(Errno::NOTEMPTY | Errno::EXIST) => self.empty(here).map(|()| None),
            Err(e) => Err(self.error(e, None)),
        }
    }

    /// The folder above `here`, if it is the one the walk came down from: a
    /// folder moved elsewhere meanwhile must not take the walk there.
    fn go_up(&self, here: &OwnedFd) -> Result<OwnedFd> {
        let Some(came_from) = self.levels.iter().rev().nth(1).map(|level| level.id) else {
            // `target` itself: the folder it is in was opened to begin with.
            return self.target.folder.as_fd().try_clone_to_owned().map_err(|e| io_error(e, &self.target.path));
        };
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        let above = fs::openat(here, "..", flags, Mode::empty()).map_err(|e| self.error(e, None))?;
        let id: FileId = (&fs::fstat(&above).map_err(|e| self.error(e, None))?).into();
        if id != came_from {
            bail!("{} was moved while it was being deleted: the rest is left", self.place(None).display());
        }
        Ok(above)
    }

    /// Remove everything in `folder`, the folder the walk is in, but its
    /// folders, which are left for the walk to go into.
    fn empty(&mut self, folder: &OwnedFd) -> Result<()> {
        let mut folders = Vec::new();
        for (name, is_folder) in entries(folder).map_err(|e| self.error(e, None))? {
            if is_folder {
                folders.push(name);
                continue;
            }
            match gone(fs::unlinkat(folder, &name, AtFlags::empty())) {
                Ok(()) => {}
                // Swapped for a folder since it was listed.
                Err(Errno::ISDIR) => folders.push(name),
                Err(e) => return Err(self.error(e, Some(&name))),
            }
        }
        let Some(level) = self.levels.last_mut() else { return Ok(()) };
        level.folders = folders;
        level.emptied += 1;
        if level.emptied > EMPTIED_AT_MOST {
            bail!("{} is still being added to: the rest is left", self.place(None).display());
        }
        Ok(())
    }

    /// Where the walk is, or `name` in it. Past [`MAX_PATH`] no one could
    /// use the path, so it is what was asked to be deleted.
    fn place(&self, name: Option<&OsStr>) -> PathBuf {
        let mut path = self.target.path.clone();
        let inside = self.levels.iter().skip(1).map(|level| level.name.as_os_str());
        // Entering the first level, its name is `target`'s own.
        for part in inside.chain(name.filter(|_| !self.levels.is_empty())) {
            path.push(part);
            if path.as_os_str().len() > MAX_PATH {
                return self.target.path.clone();
            }
        }
        path
    }

    fn error(&self, e: Errno, name: Option<&OsStr>) -> anyhow::Error {
        io_error(e.into(), &self.place(name))
    }
}

/// `removed`, where already gone is as good as removed.
fn gone(removed: rustix::io::Result<()>) -> rustix::io::Result<()> {
    match removed {
        Err(Errno::NOENT) => Ok(()),
        removed => removed,
    }
}

/// What is in `folder`, and whether each is a folder itself (a symlink to
/// one isn't).
fn entries(folder: &OwnedFd) -> rustix::io::Result<Vec<(OsString, bool)>> {
    let mut found = Vec::new();
    for entry in fs::Dir::read_from(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        let folder = match entry.file_type() {
            // Not every file system says.
            fs::FileType::Unknown => fs::statat(folder, name, AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|st| is_folder(&st)),
            kind => kind == fs::FileType::Directory,
        };
        found.push((OsStr::from_bytes(name.to_bytes()).to_owned(), folder));
    }
    Ok(found)
}

#[cfg(test)]
mod tests;
