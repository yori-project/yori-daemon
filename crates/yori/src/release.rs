//! Which releases this `yori` fetches, and what it checks them with: fetching
//! and checking are `yori-release`'s.
//!
//! `YORI_RELEASES` names another place to fetch from (the scenarios'
//! stand-in, a `file://` folder laid out as the repository's downloads
//! are): the signature is what's trusted, never the place.

use anyhow::{Result, bail};
use std::path::{Path, PathBuf};
use yori_release::{Program, PublicKey, Sums, Which};

/// The release this build is, if the release pipeline built it (`0.2.0`):
/// what a server is given to match it. A debug build
/// (the tests') takes `YORI_RELEASE_AS` (a version) in its place.
pub fn ours() -> Option<String> {
    #[cfg(debug_assertions)]
    if let Ok(v) = std::env::var("YORI_RELEASE_AS")
        && !v.is_empty()
    {
        return Some(v);
    }
    let v = yori_version::Version::parse(yori_version::stamped!());
    v.released.then(|| v.release.to_string())
}

/// Where releases are fetched from: where joint releases are published
/// ([`Program::releases`]), or `YORI_RELEASES`.
pub fn releases() -> String {
    match std::env::var("YORI_RELEASES") {
        Ok(r) if !r.is_empty() => r.trim_end_matches('/').to_string(),
        _ => Program::Yori.releases().to_string(),
    }
}

/// Releases are fetched from somewhere `YORI_RELEASES` names, not from
/// where they are published.
pub fn is_stand_in() -> bool {
    releases() != Program::Yori.releases()
}

/// The key releases are checked with. A debug build (the tests' and
/// scenarios') takes `YORI_RELEASE_KEY` (a public key's base64) in its
/// place, to check a stand-in release; a release build never does.
fn key() -> Result<PublicKey> {
    #[cfg(debug_assertions)]
    if let Ok(k) = std::env::var("YORI_RELEASE_KEY")
        && !k.is_empty()
    {
        return PublicKey::from_base64(k.trim()).map_err(|e| anyhow::anyhow!("YORI_RELEASE_KEY: {e}"));
    }
    yori_release::built_in_key()
}

/// What a release is fetched for, and so what a refusal of it says.
pub enum Purpose {
    /// Installing it, here or on a server.
    Install,
    /// Telling of it, as a newer release to update to.
    Offer,
}

/// Fetch `which`'s checksum list and signature into `dir` from where this
/// `yori` fetches, and check them with its key, as a joint release's: the
/// one check every install from a release, and every offer of one, goes
/// through. A list lacking any of a joint release's files is refused,
/// saying what it lacks and that nothing came of it (`release 0.1.0 lacks
/// Yori-macos-aarch64.zip and yori-macos-aarch64: nothing was installed`).
pub async fn fetch_sums(which: &Which, dir: &Path, purpose: Purpose) -> Result<Sums> {
    let sums = yori_release::fetch_sums(&releases(), &key()?, Program::Yori, which, dir).await?;
    let missing = sums.missing_joint();
    let names = match missing.as_slice() {
        [] => return Ok(sums),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    let outcome = match purpose {
        Purpose::Install => ": nothing was installed",
        Purpose::Offer => ", so it isn't offered",
    };
    bail!("release {} lacks {names}{outcome}", sums.version)
}

/// Fetch `file` of the release `sums` is into `dir` from where this `yori`
/// fetches, checked against the list.
pub async fn fetch_file(sums: &Sums, file: &str, dir: &Path) -> Result<PathBuf> {
    yori_release::fetch_file(&releases(), sums, file, dir).await
}
