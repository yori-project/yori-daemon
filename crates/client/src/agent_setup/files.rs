//! Atomic replacement of the observed regular file, through any symlink.

use super::{Setup, instructions, servers};
use std::{
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    time::SystemTime,
};
use tempfile::NamedTempFile;

pub(super) enum Kind {
    Instructions,
    Server(servers::Schema),
}

pub(super) enum Edit {
    Content(String),
    Skip(&'static str),
}

pub(super) fn change(path: &Path, root: Option<&Path>, setup: &Setup<'_>, kind: Kind) -> io::Result<String> {
    let original = Original::read(path, root)?;
    let edit = match kind {
        Kind::Instructions => Edit::Content(instructions::merge(&original.text, setup.action)?),
        Kind::Server(schema) => servers::merge(&schema, &original.text, setup)?,
    };
    let content = match edit {
        Edit::Skip(reason) => return Ok(format!("skipped ({reason})")),
        Edit::Content(text) => text,
    };
    if original.text == content {
        return Ok("unchanged".into());
    }
    if setup.dry_run {
        return Ok("would change".into());
    }
    original.replace(path, root, &content)?;
    Ok("changed".into())
}

#[derive(PartialEq)]
struct Original {
    target: PathBuf,
    text: String,
    modified: Option<SystemTime>,
    mode: Option<fs::Permissions>,
}

impl Original {
    fn read(path: &Path, root: Option<&Path>) -> io::Result<Self> {
        let (target, exists) = resolve(path)?;
        if root.is_some_and(|dir| !target.starts_with(dir)) {
            return Err(io::Error::other("file outside isolated home"));
        }
        if !exists {
            return Ok(Self { target, text: String::new(), modified: None, mode: None });
        }
        let meta = fs::metadata(&target)?;
        if !meta.is_file() {
            return Err(io::Error::other("expected a regular file"));
        }
        let text = fs::read_to_string(&target)?;
        Ok(Self { target, text, modified: Some(meta.modified()?), mode: Some(meta.permissions()) })
    }

    fn stage(&self, content: &str) -> io::Result<NamedTempFile> {
        let mut temp = NamedTempFile::new_in(parent(&self.target)?)?;
        temp.write_all(content.as_bytes())?;
        if let Some(mode) = &self.mode {
            temp.as_file().set_permissions(mode.clone())?;
        }
        temp.as_file().sync_all()?;
        Ok(temp)
    }

    fn replace(&self, path: &Path, root: Option<&Path>, content: &str) -> io::Result<()> {
        let temp = self.stage(content)?;
        if Self::read(path, root)? != *self {
            return Err(io::Error::other("file changed during setup, retry"));
        }
        if self.modified.is_none() {
            temp.persist_noclobber(&self.target).map_err(|e| e.error)?;
        } else {
            temp.persist(&self.target).map_err(|e| e.error)?;
        }
        Ok(())
    }
}

// A dangling symlink is an error. Only a missing directory entry may be created.
fn resolve(path: &Path) -> io::Result<(PathBuf, bool)> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok((path.canonicalize()?, true)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let folder = parent(path)?.canonicalize()?;
            let name = path.file_name().ok_or_else(|| io::Error::other("missing file name"))?;
            Ok((folder.join(name), false))
        }
        Err(e) => Err(e),
    }
}

fn parent(path: &Path) -> io::Result<&Path> {
    path.parent().ok_or_else(|| io::Error::other("expected a containing folder"))
}

#[test]
fn an_edit_after_reading_is_never_overwritten() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings");
    fs::write(&path, "before").unwrap();
    let old = Original::read(&path, None).unwrap();
    fs::write(&path, "edited").unwrap();
    assert!(old.replace(&path, None, "ours").is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "edited");
}
