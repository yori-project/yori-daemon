//! Open layout files off the runtime. A name can only address a file within layouts.

use super::paths;
use anyhow::{Context as _, Result, ensure};
use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Component, Path, PathBuf};

const MAX_FILE: u64 = 4 << 20;

pub(super) fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && !name.contains(['/', '\\', '\0'])
        && matches!(Path::new(name).components().next(), Some(Component::Normal(_)))
}

pub(super) fn custom(dir: &Path) -> Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("listing {}", dir.display())),
    };
    let root = dir.canonicalize()?;
    let mut names = Vec::new();
    for entry in entries {
        let Ok(name) = entry?.file_name().into_string() else { continue };
        if is_listed_layout(&root, &name)? {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

fn is_listed_layout(root: &Path, name: &str) -> io::Result<bool> {
    if name.starts_with('.') || !valid_name(name) {
        return Ok(false);
    }
    match resolve(root, name) {
        Ok(path) => Ok(path.starts_with(root) && path.metadata()?.is_file()),
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => Ok(false),
        Err(e) => Err(e),
    }
}

fn resolve(root: &Path, name: &str) -> io::Result<PathBuf> {
    root.join(name).join("layout.json").canonicalize()
}

pub(super) fn named(name: &str) -> Result<String> {
    ensure!(valid_name(name), "expected a single layout name");
    let root = paths::layouts()?.canonicalize()?;
    let path = resolve(&root, name)?;
    let relative = path.strip_prefix(&root).context("layout points outside the layouts folder")?;
    read(open_inside(&root, relative)?)
}

// Resolve allowed links first, then prevent any component from becoming
// a link between the containment check and opening the file.
#[cfg(unix)]
fn open_inside(root: &Path, relative: &Path) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags, open, openat};
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY;
    let mut dir = open(root, flags | OFlags::DIRECTORY, Mode::empty())?;
    let mut parts = relative.iter().peekable();
    while let Some(part) = parts.next() {
        let mode = if parts.peek().is_some() { flags | OFlags::DIRECTORY } else { flags };
        dir = openat(dir, part, mode, Mode::empty())?;
    }
    Ok(dir.into())
}

#[cfg(not(unix))]
fn open_inside(root: &Path, relative: &Path) -> io::Result<File> {
    File::open(root.join(relative))
}

pub(super) fn read_path(path: &Path) -> Result<String> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    read(options.open(path)?)
}

fn read(file: File) -> Result<String> {
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "expected a regular file");
    ensure!(meta.len() <= MAX_FILE, "file exceeds 4 MiB");
    let mut text = String::new();
    let mut bounded = file.take(MAX_FILE);
    bounded.read_to_string(&mut text).context("reading UTF-8 text")?;
    ensure!(bounded.limit() > 0 || bounded.get_ref().metadata()?.len() <= MAX_FILE, "file exceeds 4 MiB");
    Ok(text)
}
