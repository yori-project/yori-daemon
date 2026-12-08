//! Naming Ghostty's source from `YORI_VT_GHOSTTY`, reading nothing large.

use std::ffi::OsString;
use std::path::PathBuf;

/// The setting that names a local copy of Ghostty's source.
pub const SOURCE_SETTING: &str = "YORI_VT_GHOSTTY";

/// Where Ghostty's source comes from.
pub enum Source {
    /// Nothing set: GitHub's archive of the pinned commit.
    Download,
    /// A folder holding `.git` (a folder, or a submodule's or worktree's
    /// file): built at its own commit.
    Checkout(PathBuf),
    /// Any other folder: it must hold exactly the pinned tree.
    Folder(PathBuf),
}

/// The source `setting` (the value of [`SOURCE_SETTING`]) names. Whether
/// `<folder>/.git` exists is the only test: git is never asked to search
/// upward, so a copy inside another repository stays a plain folder.
pub fn named(setting: Option<OsString>) -> Result<Source, String> {
    let Some(value) = setting.filter(|v| !v.is_empty()) else {
        return Ok(Source::Download);
    };
    let folder = PathBuf::from(value);
    // A build script runs in the package's folder, which means nothing to
    // whoever set it.
    if !folder.is_absolute() {
        return Err(format!("{SOURCE_SETTING} is {}, which isn't an absolute path", folder.display()));
    }
    if !folder.is_dir() {
        return Err(format!("{SOURCE_SETTING} is {}, which isn't a folder", folder.display()));
    }
    if folder.join(".git").exists() { Ok(Source::Checkout(folder)) } else { Ok(Source::Folder(folder)) }
}

#[cfg(test)]
#[path = "tests/source.rs"]
mod tests;
