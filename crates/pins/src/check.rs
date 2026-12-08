//! `yori-pins check`: the Ghostty checkout `YORI_VT_GHOSTTY` names (the
//! submodule, here) and the pins agree, in commit and tree, and the tree
//! is one GitHub's archive gives unchanged on every file system.

use std::path::{Path, PathBuf};

use crate::archive_attributes::refuse_archive_attributes;
use crate::git_fence::checkout_commit;
use crate::pins::Pins;
use crate::portable_paths::refuse_unportable_paths;
use crate::source::{self, SOURCE_SETTING, Source};
use crate::tree_from_git::read_commit_tree;
use crate::tree_hash::tree_sha256;

/// Check the checkout `YORI_VT_GHOSTTY` names against the pins at
/// `pins_path`.
pub fn check(pins_path: &Path) -> Result<(), String> {
    check_checkout(pins_path, &checkout(source::named(std::env::var_os(SOURCE_SETTING))?)?)
}

/// Hash the commit at the checkout's HEAD and require it to be the pinned
/// commit with the pinned tree; on a mismatch, the lines to paste.
fn check_checkout(pins_path: &Path, checkout: &Path) -> Result<(), String> {
    let pins = Pins::read(pins_path)?;
    let head = checkout_commit(checkout)?;
    let sha256 = pinnable_tree_sha256(checkout, &head)?;
    if head == pins.ghostty_commit && sha256 == pins.ghostty_tree_sha256 {
        eprintln!("Ghostty in {} is at the pinned commit {head}, with the pinned tree", checkout.display());
        return Ok(());
    }
    Err(format!(
        "Ghostty in {} doesn't match {}: its HEAD is {head}, whose tree's SHA-256 is {sha256}. \
         If the checkout is where it should be, put these lines in the pins:\n\
         GHOSTTY_COMMIT={head}\nGHOSTTY_TREE_SHA256={sha256}",
        checkout.display(),
        pins_path.display()
    ))
}

/// The checkout to read: only a git checkout has the commit's objects.
fn checkout(source: Source) -> Result<PathBuf, String> {
    match source {
        Source::Checkout(folder) => Ok(folder),
        Source::Folder(folder) => Err(format!(
            "{SOURCE_SETTING} is {}, which isn't a git checkout: the check reads the commit's own objects",
            folder.display()
        )),
        Source::Download => Err(format!(
            "{SOURCE_SETTING} isn't set: the check reads a git checkout of Ghostty \
             (this repository's .cargo/config.toml names vendor/ghostty, for cargo run)"
        )),
    }
}

/// The SHA-256 of `commit`'s tree, refusing a tree GitHub's archive
/// wouldn't hold unchanged, or that some file system couldn't unpack as
/// it is.
fn pinnable_tree_sha256(checkout: &Path, commit: &str) -> Result<String, String> {
    let tree = read_commit_tree(checkout, commit)?;
    refuse_archive_attributes(&tree.attributes)?;
    refuse_unportable_paths(&tree.entries)?;
    Ok(tree_sha256(tree.entries))
}

#[cfg(test)]
mod tests;
