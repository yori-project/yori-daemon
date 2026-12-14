//! Where a folder is, known by what it is rather than how it was written,
//! so that two paths to one folder compare equal however they reach it:
//! symbolic links, macOS firmlinks, bind mounts, a case-insensitive volume.

use std::ffi::OsString;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

/// What a file system says a folder is: its device and inode on Unix, or
/// its canonical path (folded to lowercase) elsewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Identity {
    #[cfg(unix)]
    Unix { device: u64, inode: u64 },
    #[cfg(not(unix))]
    Path(String),
}

impl Identity {
    fn of(path: &Path) -> Option<Identity> {
        #[cfg(unix)]
        {
            let found = std::fs::metadata(path).ok()?;
            Some(Identity::Unix { device: found.dev(), inode: found.ino() })
        }
        #[cfg(not(unix))]
        {
            let canonical = std::fs::canonicalize(path).ok()?;
            Some(Identity::Path(canonical.to_string_lossy().to_ascii_lowercase()))
        }
    }
}

fn root_of(path: &Path) -> PathBuf {
    let mut root = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Prefix(p) => root.push(p.as_os_str()),
            Component::RootDir => {
                root.push(part.as_os_str());
                break;
            }
            _ => break,
        }
    }
    if root.as_os_str().is_empty() { PathBuf::from("/") } else { root }
}

/// A folder as its deepest existing part (the anchor, with every folder
/// above it) and the parts below that don't exist yet (the tail).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Located {
    anchor: Identity,
    /// The anchor's parent, its parent's, and so on up to the root.
    above: Vec<Identity>,
    /// As written, `.` dropped and each `..` taking back the part before it.
    tail: Vec<OsString>,
}

impl Located {
    /// Where the absolute `path` is now, walked as the kernel walks it:
    /// each symbolic link followed where it stands, then `..` from where it
    /// led. A link to a folder that doesn't exist yet is followed as far as
    /// its target does, as making the folders through it would. Parts that
    /// don't exist yet are taken as written, a `..` after one taking it
    /// back, as making the folders would.
    pub(crate) fn of(path: &Path) -> Located {
        debug_assert!(path.is_absolute(), "only an absolute folder is located: {}", path.display());
        let mut walk = Walk { anchor: root_of(path), tail: Vec::new(), links_left: LINKS_FOLLOWED };
        let mut to_walk = parts_of(path);
        while let Some(part) = to_walk.pop() {
            match part {
                Part::Up => walk.up(),
                Part::Down(name) => {
                    if let Some(target) = walk.down(name) {
                        to_walk.extend(parts_of(&target));
                    }
                }
            }
        }
        let identity = Identity::of(&walk.anchor).expect("the anchor of a folder exists: it was just found");
        let above = walk.anchor.ancestors().skip(1).filter_map(Identity::of).collect();
        Located { anchor: identity, above, tail: walk.tail }
    }

    /// This folder is `outer`, or is somewhere inside it.
    pub(crate) fn is_within(&self, outer: &Located) -> bool {
        if outer.tail.is_empty() {
            return outer.anchor == self.anchor || self.above.contains(&outer.anchor);
        }
        self.anchor == outer.anchor && self.tail.starts_with(&outer.tail)
    }

    /// The two are one folder.
    pub(crate) fn is_same(&self, other: &Located) -> bool {
        self.is_within(other) && other.is_within(self)
    }

    /// `inner` is inside this folder, and isn't it.
    pub(crate) fn holds(&self, inner: &Located) -> bool {
        inner.is_within(self) && !self.is_same(inner)
    }
}

/// How many links to folders not there yet a walk follows before taking
/// the rest as written: the kernel's own limit, so a loop of links ends.
const LINKS_FOLLOWED: usize = 40;

/// One part of a path still to walk.
enum Part {
    Up,
    Down(OsString),
}

/// `path`'s parts, the first last, to be taken from the end.
fn parts_of(path: &Path) -> Vec<Part> {
    let parts = path.components().filter_map(|part| match part {
        Component::Prefix(_) | Component::RootDir | Component::CurDir => None,
        Component::ParentDir => Some(Part::Up),
        Component::Normal(name) => Some(Part::Down(name.to_os_string())),
    });
    parts.rev().collect()
}

/// A walk so far: the deepest existing folder reached, and the parts
/// below it that don't exist yet.
struct Walk {
    /// Canonical, so its parent is the real one.
    anchor: PathBuf,
    tail: Vec<OsString>,
    links_left: usize,
}

impl Walk {
    fn up(&mut self) {
        if self.tail.pop().is_none() {
            self.anchor.pop();
        }
    }

    /// Steps into `name`. When it is a link to something not there yet,
    /// the walk goes back to where the link's target starts from and
    /// returns the target, still to walk.
    fn down(&mut self, name: OsString) -> Option<PathBuf> {
        if !self.tail.is_empty() {
            self.tail.push(name);
            return None;
        }
        let at = self.anchor.join(&name);
        if let Ok(found) = at.canonicalize() {
            self.anchor = found;
            return None;
        }
        match std::fs::read_link(&at) {
            Ok(target) if self.links_left > 0 => {
                self.links_left -= 1;
                if target.is_absolute() {
                    self.anchor = root_of(&target);
                }
                Some(target)
            }
            _ => {
                self.tail.push(name);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests;
