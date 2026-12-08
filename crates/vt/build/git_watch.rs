//! The paths whose change can mean a git checkout is at another commit, for
//! cargo's `rerun-if-changed`.

use std::path::{Path, PathBuf};

use crate::git_fence::{git, run_git};

/// What git keeps the checked-out commit in: `HEAD`, the packed refs, the
/// branches' folder (cargo watches a folder whole) and, in git's newer ref
/// format, `reftable/`. Only those that exist: cargo reruns the script on
/// every build for a watched path that is missing.
pub fn watched_paths(source: &Path) -> Result<Vec<PathBuf>, String> {
    const NAMES: [&str; 4] = ["HEAD", "packed-refs", "refs/heads", "reftable"];
    let mut command = git(source);
    // Absolute: a relative one would be taken from the package's folder.
    command.args(["rev-parse", "--path-format=absolute"]);
    for name in NAMES {
        command.args(["--git-path", name]);
    }
    let out = run_git(&mut command)?;
    let paths = String::from_utf8_lossy(&out).lines().map(PathBuf::from).filter(|p| p.exists()).collect();
    Ok(paths)
}

#[cfg(test)]
#[path = "tests/git_watch.rs"]
mod tests;
