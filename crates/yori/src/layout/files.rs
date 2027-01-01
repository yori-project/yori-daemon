//! Open layout files off the runtime. A name can only address a file within layouts.

use super::paths;
use anyhow::{Context as _, Result, ensure};
use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Component, Path};

const MAX_FILE: u64 = 4 << 20;
const MAX_CUSTOM: usize = 256;
const MAX_ENTRIES: usize = 4 * MAX_CUSTOM;

pub(super) fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0'])
        && matches!(Path::new(name).components().next(), Some(Component::Normal(_)))
}

pub(super) fn custom(dir: &Path) -> Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("listing {}", dir.display())),
    };
    Ok(listed_names(&dir.canonicalize()?, entries))
}

fn listed_names(root: &Path, entries: impl Iterator<Item = io::Result<fs::DirEntry>>) -> Vec<String> {
    let mut names: Vec<_> = entries
        .take(MAX_ENTRIES)
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| is_listed_layout(root, name))
        .take(MAX_CUSTOM)
        .collect();
    names.sort();
    names
}

fn is_listed_layout(root: &Path, name: &str) -> bool {
    valid_name(name)
        && !super::BUILT_INS.iter().any(|built_in| name.eq_ignore_ascii_case(built_in))
        && open_named(root, name).is_ok_and(|file| file.metadata().is_ok_and(|meta| meta.is_file()))
}

pub(super) fn named(name: &str) -> Result<String> {
    let root = paths::layouts()?.canonicalize()?;
    read(open_named(&root, name)?)
}

fn open_named(root: &Path, name: &str) -> Result<File> {
    let path = root.join(name).join("layout.json").canonicalize()?;
    let relative = path.strip_prefix(root).context("layout points outside the layouts folder")?;
    Ok(open_inside(root, relative)?)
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

pub(crate) fn read_path(path: &Path) -> Result<String> {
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
    read_text(file)
}

pub(crate) fn read_text(file: impl io::Read) -> Result<String> {
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_FILE, "file exceeds 4 MiB");
    String::from_utf8(bytes).context("reading UTF-8 text")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_entries_count_towards_the_scan_limit() {
        let mut entries = std::iter::repeat_with(|| Err(io::ErrorKind::PermissionDenied.into())).take(1025);
        assert!(listed_names(Path::new("."), &mut entries).is_empty());
        assert_eq!(entries.count(), 1);
    }

    #[test]
    fn a_stream_without_a_known_length_cannot_be_silently_truncated() {
        let mut stream = io::repeat(b'x').take(MAX_FILE + 2);
        let result = read_text(&mut stream);
        assert_eq!(result.err().unwrap().to_string(), "file exceeds 4 MiB");
        assert_eq!(stream.limit(), 1);
    }

    #[test]
    fn the_size_limit_takes_precedence_over_a_split_utf8_character() {
        let stream = io::repeat(b'x').take(MAX_FILE - 1).chain("界".as_bytes());
        assert_eq!(read_text(stream).unwrap_err().to_string(), "file exceeds 4 MiB");
    }
}
