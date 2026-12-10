//! Every file on disk this build reads, of a kind it knows, as a hand-over's
//! check takes it: where it is, its kind, and what it says of itself. Only
//! the places each kind says its files are at are looked at, and of each
//! file only as much as tells its major and features. A file this build
//! leaves alone (a newer major, a feature it lacks) stays as it is for the
//! release that wrote it, and a file that doesn't read as its kind (cut
//! short, damaged) is passed over: neither keeps a successor out.

use super::check::FileFound;
use anyhow::{Context as _, Result};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use yori_proto::keeping::{FileKind, Lies, Step};

/// Every file under `home` of one of `kinds` that this build reads.
pub(crate) fn files_found(home: &Path, kinds: &[FileKind]) -> Result<Vec<FileFound>> {
    let mut found = Vec::new();
    for kind in kinds {
        let paths = files_of(home, kind).with_context(|| format!("listing the files of {}", kind.kind))?;
        for path in paths {
            found.extend(read_as(kind, path)?);
        }
    }
    Ok(found)
}

/// Where `kind`'s files are under `home`.
fn files_of(home: &Path, kind: &FileKind) -> std::io::Result<Vec<PathBuf>> {
    match &kind.lies {
        Lies::Bare { at } => at(home),
        Lies::Text { at, .. } => Ok(vec![at(home)]),
        Lies::Magic { folder, path, .. } => {
            let mut places = vec![folder(home)];
            walk(&mut places, path)?;
            Ok(places)
        }
    }
}

/// `places`, each followed along `path`.
fn walk(places: &mut Vec<PathBuf>, path: &[Step]) -> std::io::Result<()> {
    for step in path {
        match step {
            Step::Named(name) => places.iter_mut().for_each(|place| place.push(name)),
            Step::Each(is) => *places = entries(places, *is)?,
            Step::Steps(steps) => walk(places, steps)?,
        }
    }
    Ok(())
}

/// The entries of each of `places` (those that are folders) whose name
/// `is` one, but for those starting with a dot, and links.
fn entries(places: &[PathBuf], is: fn(&str) -> bool) -> std::io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for place in places {
        let listed = match std::fs::read_dir(place) {
            Ok(listed) => listed,
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => continue,
            Err(e) => return Err(e),
        };
        for entry in listed {
            let entry = entry?;
            let taken = entry.file_name().to_str().is_some_and(|name| !name.starts_with('.') && is(name));
            if taken && !entry.file_type()?.is_symlink() {
                found.push(entry.path());
            }
        }
    }
    Ok(found)
}

/// The file at `path` as `kind`, if it is one this build reads: none when
/// there is no such file (or it is no plain file), it doesn't read as one,
/// or this build leaves it alone.
fn read_as(kind: &FileKind, path: PathBuf) -> Result<Option<FileFound>> {
    let reading = || format!("reading {}", path.display());
    let file = match std::fs::symlink_metadata(&path) {
        Ok(found) if found.is_file() => std::fs::File::open(&path).with_context(reading)?,
        Ok(_) => return Ok(None),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(reading),
    };
    let on_disk = kind.on_disk(&mut std::io::BufReader::new(file)).with_context(reading)?;
    let read_here = on_disk.filter(|on_disk| kind.reads_file(on_disk));
    Ok(read_here.map(|on_disk| FileFound { path, kind: kind.kind.clone(), on_disk }))
}
