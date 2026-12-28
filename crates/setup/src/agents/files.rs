//! Atomic replacement of the regular file an edit was worked out from, through
//! any symlink.

use crate::Reason;
use std::fs;
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use tempfile::NamedTempFile;

/// Agents write their settings while they run, so one change is tried again.
const TRIES: usize = 2;

/// Replace the text of `path` with what `edit` makes of it. `inside`: refuse
/// any file that isn't in that folder, for tests.
pub(super) fn change(
    path: &Path,
    inside: Option<&Path>,
    edit: impl Fn(&str) -> Result<String, Reason>,
) -> Result<(), Reason> {
    for _ in 0..TRIES {
        let original = Original::read(path, inside)?;
        let updated = edit(&original.text)?;
        if updated == original.text {
            return Ok(());
        }
        match original.replace(path, inside, &updated) {
            Err(Reason::ChangedMeanwhile) => {}
            done => return done,
        }
    }
    Err(Reason::ChangedMeanwhile)
}

/// The text of `path`, or `None` when there is no such file.
pub(super) fn read(path: &Path) -> Result<Option<String>, Reason> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == ErrorKind::NotFound && !path.is_symlink() => Ok(None),
        Err(_) => Err(Reason::Unreadable),
    }
}

#[derive(PartialEq)]
struct Original {
    target: PathBuf,
    text: String,
    modified: Option<SystemTime>,
    mode: Option<fs::Permissions>,
}

impl Original {
    fn read(path: &Path, inside: Option<&Path>) -> Result<Self, Reason> {
        let (target, exists) = resolve(path).map_err(|_| Reason::Unreadable)?;
        if inside.is_some_and(|folder| !target.starts_with(folder)) {
            return Err(Reason::NotWritable);
        }
        if !exists {
            return Ok(Self { target, text: String::new(), modified: None, mode: None });
        }
        let read = || -> io::Result<Self> {
            let meta = fs::metadata(&target)?;
            if !meta.is_file() {
                return Err(io::Error::other("not a regular file"));
            }
            let text = fs::read_to_string(&target)?;
            Ok(Self { target: target.clone(), text, modified: Some(meta.modified()?), mode: Some(meta.permissions()) })
        };
        read().map_err(|_| Reason::Unreadable)
    }

    fn replace(&self, path: &Path, inside: Option<&Path>, updated: &str) -> Result<(), Reason> {
        let staged = self.stage(updated).map_err(|_| Reason::NotWritable)?;
        if Self::read(path, inside)? != *self {
            return Err(Reason::ChangedMeanwhile);
        }
        if self.modified.is_some() {
            staged.persist(&self.target).map_err(|_| Reason::NotWritable)?;
            return Ok(());
        }
        match staged.persist_noclobber(&self.target) {
            Ok(_) => Ok(()),
            Err(e) if e.error.kind() == ErrorKind::AlreadyExists => Err(Reason::ChangedMeanwhile),
            Err(_) => Err(Reason::NotWritable),
        }
    }

    fn stage(&self, updated: &str) -> io::Result<NamedTempFile> {
        let mut staged = NamedTempFile::new_in(parent(&self.target)?)?;
        staged.write_all(updated.as_bytes())?;
        if let Some(mode) = &self.mode {
            staged.as_file().set_permissions(mode.clone())?;
        }
        staged.as_file().sync_all()?;
        Ok(staged)
    }
}

/// Where `path` leads, and whether a file is there. A link that leads nowhere
/// is an error: writing through it would guess at what its owner meant.
fn resolve(path: &Path) -> io::Result<(PathBuf, bool)> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok((path.canonicalize()?, true)),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let name = path.file_name().ok_or_else(|| io::Error::other("missing file name"))?;
            Ok((parent(path)?.canonicalize()?.join(name), false))
        }
        Err(e) => Err(e),
    }
}

fn parent(path: &Path) -> io::Result<&Path> {
    path.parent().ok_or_else(|| io::Error::other("no containing folder"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_after_reading_is_never_overwritten() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings");
        for before in [None, Some("before")] {
            let _ = fs::remove_file(&path);
            if let Some(text) = before {
                fs::write(&path, text).unwrap();
            }
            let original = Original::read(&path, None).unwrap();
            fs::write(&path, "edited").unwrap();
            assert_eq!(original.replace(&path, None, "ours"), Err(Reason::ChangedMeanwhile), "{before:?}");
            assert_eq!(fs::read_to_string(&path).unwrap(), "edited");
        }
    }

    #[test]
    fn a_file_changed_once_meanwhile_is_edited_as_it_is_now() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings");
        fs::write(&path, "before").unwrap();
        let first = std::cell::Cell::new(true);
        change(&path, None, |text| {
            if first.replace(false) {
                fs::write(&path, "their longer edit").unwrap();
            }
            Ok(format!("{text} and ours"))
        })
        .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "their longer edit and ours");
    }
}
