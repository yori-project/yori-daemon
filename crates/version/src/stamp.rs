//! The stamping rule, for a program's build script: the version that
//! program says is its own package's version, `+`, the commit its own
//! folder is at, and `.local` unless the release pipeline built it.
//!
//! - `0.2.0+a1b2c3d`: the release pipeline's build of tag `v0.2.0`
//!   (`YORI_RELEASE=0.2.0`, which must be the package's version);
//! - `0.2.0+a1b2c3d.local`: built anywhere else (`just install`, a
//!   branch, uncommitted work), even of a tagged commit;
//! - `0.2.0+unknown.local`: built outside a git checkout.
//!
//! Everything after `+` is semver build metadata: daemons compare release
//! versions without it, so older builds read the new string unchanged.
//! The build script reruns when the checkout moves to another commit,
//! never on an edit, so changing a file doesn't rebuild everything that
//! says the version.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Stamp the package whose build script calls this: its code then reads
/// its version with [`crate::stamped`]. Each program stamps its own, so
/// none says another package's version, wherever its crates come from.
/// Panics, failing the build, when the release pipeline asks for a
/// version the package isn't.
pub fn stamp() {
    let given = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    for line in stamp_lines(&given).unwrap_or_else(|why| panic!("{why}")) {
        println!("{line}");
    }
}

/// What a build script prints to stamp the package cargo builds it for,
/// as `given` reads the build script's environment: when to run again,
/// then the version, of that package (`CARGO_PKG_VERSION`), never of this
/// crate.
fn stamp_lines(given: &dyn Fn(&str) -> Option<String>) -> Result<Vec<String>, String> {
    let version = given("CARGO_PKG_VERSION").ok_or("cargo sets CARGO_PKG_VERSION for a build script")?;
    let mut lines = vec![
        "cargo:rerun-if-env-changed=YORI_RELEASE".to_string(),
        "cargo:rerun-if-env-changed=YORI_COMMIT".to_string(),
    ];
    let commit = match given("YORI_COMMIT") {
        Some(commit) => Some(short(&commit)?),
        None => {
            let folder = PathBuf::from(given("CARGO_MANIFEST_DIR").ok_or("cargo sets CARGO_MANIFEST_DIR")?);
            lines.extend(git_watched(&folder));
            git(&folder, &["rev-parse", "--short=7", "HEAD"])
        }
    };
    let stamp = stamped(&version, commit.as_deref(), given("YORI_RELEASE").as_deref())?;
    // The variable `stamped!` reads.
    lines.push(format!("cargo:rustc-env=YORI_VERSION={stamp}"));
    Ok(lines)
}

/// What a build of a package at `version` says, built from `commit` (none
/// outside a git checkout), for the release `release` names (`v0.2.0` or
/// `0.2.0`) when the release pipeline builds it.
fn stamped(version: &str, commit: Option<&str>, release: Option<&str>) -> Result<String, String> {
    let Some(release) = release else {
        return Ok(format!("{version}+{}.local", commit.unwrap_or("unknown")));
    };
    let release = release.strip_prefix('v').unwrap_or(release);
    if release != version {
        return Err(format!(
            "YORI_RELEASE is {release}, but the package's version is {version}: tag the version in Cargo.toml"
        ));
    }
    let commit = commit.ok_or("a release is built from a git checkout (or with YORI_COMMIT set)")?;
    Ok(format!("{version}+{commit}"))
}

/// The first 7 hex digits of a commit, as `git rev-parse --short=7` says it.
fn short(commit: &str) -> Result<String, String> {
    if !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("YORI_COMMIT must be a commit's hex digits".into());
    }
    Ok(commit.chars().take(7).collect::<String>().to_ascii_lowercase())
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// Run again when HEAD moves: HEAD itself, the branch it names, and the
/// packed refs (a branch can live there instead). None outside a checkout.
fn git_watched(dir: &Path) -> Vec<String> {
    let Some(git_dir) = git(dir, &["rev-parse", "--absolute-git-dir"]) else { return Vec::new() };
    let git_dir = PathBuf::from(git_dir);
    let common =
        git(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).map_or(git_dir.clone(), PathBuf::from);
    let mut watched = vec![git_dir.join("HEAD"), common.join("packed-refs")];
    watched.extend(git(dir, &["symbolic-ref", "-q", "HEAD"]).map(|branch| common.join(branch)));
    watched.iter().map(|path| format!("cargo:rerun-if-changed={}", path.display())).collect()
}

#[cfg(test)]
mod tests;
