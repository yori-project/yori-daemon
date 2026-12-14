//! Ghostty's source for the pinned commit: GitHub's archive of it,
//! downloaded once into the cache and checked against the pinned tree, and
//! the same check for a local copy.

use std::path::{Path, PathBuf};

use crate::cache_entry::{locked, rename_into_place, work_folder};
use crate::download::{download_file, offline};
use crate::pins::Pins;
use crate::source::SOURCE_SETTING;
use crate::tree_from_archive::tree_from_archive;
use crate::tree_from_folder::tree_from_folder;
use crate::tree_hash::tree_sha256;
use crate::unpack::unpack;

/// The pinned commit's source tree in `cache`, downloaded if it isn't
/// there. A tree in the cache was checked before its rename and nothing
/// writes into it afterwards, so it isn't checked again.
pub fn fetched_source(cache: &Path, pins: &Pins) -> Result<PathBuf, String> {
    let commit = &pins.ghostty_commit;
    let sources = cache.join("ghostty-src");
    let tree = sources.join(commit);
    if tree.is_dir() {
        return Ok(tree);
    }
    let url = format!("https://github.com/ghostty-org/ghostty/archive/{commit}.tar.gz");
    if offline() {
        return Err(format!(
            "Ghostty's source for {commit} isn't in {}, and CARGO_NET_OFFLINE is true, so {url} wasn't downloaded: \
             set {SOURCE_SETTING} to a copy of Ghostty's source at that commit",
            sources.display()
        ));
    }
    let _lock = locked(&sources.join(format!("{commit}.lock")))?;
    if tree.is_dir() {
        return Ok(tree);
    }
    let work = work_folder(&sources, commit, "fetch")?;
    let (archive, unpacked) = (work.join("archive.tar.gz"), work.join("tree"));
    eprintln!("downloading Ghostty {}, about 40 MB, from {url}", &commit[..7]);
    let fetched = download_file(&url, &archive)
        .map_err(|e| format!("{e}\n(or set {SOURCE_SETTING} to a copy of Ghostty's source at {commit})"))
        .and_then(|_| check_pinned_archive(&archive, pins))
        .and_then(|()| unpack(&archive, &unpacked))
        .and_then(|()| rename_into_place(&unpacked, &tree, Path::is_dir));
    let _ = std::fs::remove_dir_all(&work);
    fetched?;
    Ok(tree)
}

/// Refuse `archive` unless its tar entries match the pinned tree (including
/// POSIX execute bits on platforms without them, such as Windows).
pub fn check_pinned_archive(archive: &Path, pins: &Pins) -> Result<(), String> {
    check_tree_hash(archive, &tree_sha256(tree_from_archive(archive)?), pins)
}

/// Refuse `folder` unless it holds exactly the pinned tree, saying both
/// SHA-256s and how to make a copy that does.
pub fn check_pinned_tree(folder: &Path, pins: &Pins) -> Result<(), String> {
    check_tree_hash(folder, &tree_sha256(tree_from_folder(folder)?), pins)
}

fn check_tree_hash(subject: &Path, got: &str, pins: &Pins) -> Result<(), String> {
    let (commit, want) = (&pins.ghostty_commit, &pins.ghostty_tree_sha256);
    if got == *want {
        return Ok(());
    }
    Err(format!(
        "{} isn't Ghostty's source at {commit}: its tree's SHA-256 is {got}, and the pin is {want}. \
         Make a copy from GitHub's archive of the commit, unchanged \
         (https://github.com/ghostty-org/ghostty/archive/{commit}.tar.gz), or else with \
         `git -c core.autocrlf=false -c core.eol=lf -c core.attributesFile=/dev/null archive {commit}`",
        subject.display()
    ))
}
