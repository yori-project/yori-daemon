//! Yori's published releases: where they are, fetching one, and
//! checking it against a release key before anything of it is used.
//!
//! A release is a version (`v0.2.0`) of its program's releases
//! ([`Program::releases`]): a build per system (a joint release's
//! [`JOINT`]), `SHA256SUMS` listing each one's SHA-256, and
//! `SHA256SUMS.minisig`, its minisign signature. The signature's trusted comment says the
//! version and commit (`yori 0.2.0 a1b2c3d…`), so a signed list can't be
//! passed off as another version's. Only the list is signed; each build is
//! checked against it by its SHA-256.
//!
//! Files are fetched with the system's `curl` (else `wget`), over HTTPS,
//! from the place a caller names: the signature is what's trusted, never
//! the place. Which place, and which key, are the caller's: `yori` takes
//! stand-ins for both in a debug build, and the scenarios check a real
//! release with [`built_in_key`] alone.

mod fetch;

use anyhow::{Context as _, Result, bail};

#[cfg(test)]
use fetch::LATEST_SIGNATURE;
pub use fetch::{
    fetch, fetch_file, fetch_file_as, fetch_file_resumable, fetch_resumable, fetch_sums, fetch_sums_pinned, sha256_of,
};
pub use minisign_verify::PublicKey;
#[cfg(test)]
use std::path::{Path, PathBuf};

/// The public key releases are signed with: `release.pub` in this crate,
/// minisign's format. Its key line is missing until the owner makes
/// the key (docs/engineering/releases.md).
const KEY: &str = include_str!("../release.pub");

/// The signed list of every build's SHA-256.
pub const SUMS: &str = "SHA256SUMS";

/// The checksum list's signature.
pub const SIGNATURE: &str = "SHA256SUMS.minisig";

/// The app's build for macOS (the app and its installer, zipped).
pub const APP_MACOS: &str = "Yori-macos-aarch64.zip";

/// The app for macOS as people download it: a signed and notarized disk
/// image of `Yori.app`, its own `yori` inside. Not one of [`JOINT`]: only
/// updating such an app needs it.
pub const APP_IMAGE_MACOS: &str = "Yori-macos-aarch64.dmg";

/// The files of a joint release, all of which every release `yori`
/// installs or offers holds: the app's and the daemon's three builds of
/// `yori`, by name, bytewise (the order a refusal names those missing in).
pub const JOINT: [&str; 4] = [APP_MACOS, "yori-linux-aarch64", "yori-linux-x86_64", "yori-macos-aarch64"];

/// Which release: a version (`0.2.0`), or the latest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Which {
    Latest,
    Version(String),
}

impl Which {
    /// `0.2.0` or `v0.2.0`; anything but `major.minor.patch` is refused.
    pub fn parse(version: Option<&str>) -> Result<Which> {
        let Some(v) = version else { return Ok(Which::Latest) };
        let v = v.strip_prefix('v').unwrap_or(v);
        let parts: Vec<&str> = v.split('.').collect();
        if parts.len() != 3 || parts.iter().any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) {
            bail!("{v:?} isn't a version: give one as major.minor.patch, like 0.2.0");
        }
        Ok(Which::Version(v.to_string()))
    }

    /// The address of `file` in this release, of the releases at `releases`.
    pub fn url(&self, releases: &str, file: &str) -> String {
        match self {
            Which::Latest => format!("{releases}/latest/download/{file}"),
            Which::Version(v) => format!("{releases}/download/v{v}/{file}"),
        }
    }

    pub fn shown(&self) -> String {
        match self {
            Which::Latest => "the latest release".into(),
            Which::Version(v) => format!("release {v}"),
        }
    }
}

/// The program a release's signature names first in its trusted comment
/// (`yori 0.2.0 a1b2c3d…`): a joint release's `yori`, or the relay's own
/// release's `yori-relay`. So a list of one can't pass as the other's of
/// the same number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    Yori,
    YoriRelay,
}

impl Program {
    /// As the trusted comment names it.
    pub fn name(self) -> &'static str {
        match self {
            Program::Yori => "yori",
            Program::YoriRelay => "yori-relay",
        }
    }

    /// Where its releases are published: the joint releases in the app's
    /// repository, and the relay's in its own.
    pub fn releases(self) -> &'static str {
        match self {
            Program::Yori => "https://github.com/yori-project/yori/releases",
            Program::YoriRelay => "https://github.com/yori-project/yori-relay/releases",
        }
    }
}

/// The key built into this crate, which every published release is signed
/// with.
pub fn built_in_key() -> Result<PublicKey> {
    match KEY.lines().nth(1).map(str::trim).filter(|l| !l.is_empty()) {
        Some(line) => PublicKey::from_base64(line)
            .map_err(|e| anyhow::anyhow!("the release key built into this yori is damaged: {e}")),
        None => bail!(
            "this build of yori has no release key, so it can't check a release: the owner makes one first \
             (docs/engineering/releases.md)"
        ),
    }
}

/// A release's checksum list, its signature checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sums {
    /// The version its signature says (`0.2.0`).
    pub version: String,
    /// The commit its signature says.
    pub commit: String,
    /// Each file's SHA-256 (hex) and name.
    pub files: Vec<(String, String)>,
}

impl Sums {
    /// The SHA-256 the list gives `file`.
    pub fn sha(&self, file: &str) -> Option<&str> {
        self.files.iter().find(|(_, name)| name == file).map(|(sha, _)| sha.as_str())
    }

    /// The files of a joint release ([`JOINT`]) the list lacks, in their
    /// order: none for a whole release.
    pub fn missing_joint(&self) -> Vec<&'static str> {
        JOINT.into_iter().filter(|name| self.sha(name).is_none()).collect()
    }
}

/// Check `sums` (the bytes of `SHA256SUMS`) against `signature` (the text
/// of `SHA256SUMS.minisig`) with `key`, and read it. Refused if the
/// signature isn't the key's, names another program than `program`, or says
/// another version than `which`.
pub fn checked(key: &PublicKey, program: Program, which: &Which, sums: &[u8], signature: &str) -> Result<Sums> {
    let sig = decoded(signature)?;
    key.verify(sums, &sig, false)
        .map_err(|e| anyhow::anyhow!("{} isn't signed by Yori's release key ({e}): nothing was installed", SUMS))?;
    // The trusted comment is signed too: `<program> <version> <commit>`.
    let said = sig.trusted_comment();
    let mut words = said.split_whitespace();
    let (Some(named), Some(version), Some(commit)) = (words.next(), words.next(), words.next()) else {
        bail!("the release's signature doesn't say which version it is ({said:?}): nothing was installed");
    };
    if named != program.name() {
        bail!("the release fetched is signed as {named}'s, not {}'s: nothing was installed", program.name());
    }
    if let Which::Version(v) = which
        && v != version
    {
        bail!("asked for {v}, but the release fetched is signed as {version}: nothing was installed");
    }
    Ok(Sums { version: version.to_string(), commit: commit.to_string(), files: listed(sums)? })
}

/// Verify a minisign `signature` over `data` using `key` and return its
/// signed trusted comment.
pub fn verify_detached(key: &PublicKey, data: &[u8], signature: &str) -> Result<String> {
    let sig = minisign_verify::Signature::decode(signature)
        .map_err(|e| anyhow::anyhow!("not a valid minisign signature: {e}"))?;
    key.verify(data, &sig, false).map_err(|e| anyhow::anyhow!("signature does not match Yori's release key: {e}"))?;
    Ok(sig.trusted_comment().to_string())
}

/// `signature`, the text of `SHA256SUMS.minisig`, read.
pub(crate) fn decoded(signature: &str) -> Result<minisign_verify::Signature> {
    minisign_verify::Signature::decode(signature)
        .map_err(|e| anyhow::anyhow!("{SIGNATURE} isn't a minisign signature: {e}"))
}

/// Each file's SHA-256 (hex, lower case) and name, as `sums` lists them.
fn listed(sums: &[u8]) -> Result<Vec<(String, String)>> {
    let text = std::str::from_utf8(sums).context("SHA256SUMS isn't text")?;
    let mut files = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Some((sha, name)) = line.split_once(char::is_whitespace) else {
            bail!("{SUMS} has a line that isn't a checksum: {line:?}");
        };
        let name = name.trim_start().trim_start_matches('*');
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("{SUMS} has a line that isn't a checksum: {line:?}");
        }
        files.push((sha.to_ascii_lowercase(), name.to_string()));
    }
    Ok(files)
}

/// The build of `yori` for a system that says `os` and `arch` (`uname -sm`
/// words, or Rust's: `Linux`/`linux`, `Darwin`/`macos`, `x86_64`/`amd64`,
/// `aarch64`/`arm64`), or why there is none.
pub fn build_name(os: &str, arch: &str) -> std::result::Result<String, String> {
    let arch = match arch {
        "x86_64" | "amd64" => "x86_64",
        "aarch64" | "arm64" => "aarch64",
        other => return Err(format!("its architecture, {other}, has no Yori release: x86_64 and aarch64 do")),
    };
    match os {
        "Linux" | "linux" => Ok(format!("yori-linux-{arch}")),
        "Darwin" | "macos" if arch == "aarch64" => Ok("yori-macos-aarch64".into()),
        "Darwin" | "macos" => Err("an Intel Mac has no Yori release: Apple silicon Macs do".into()),
        other => Err(format!("it runs {other}, which Yori doesn't support yet (Linux and macOS do)")),
    }
}

/// The browser tools package for a system that says `os` and `arch`, or why
/// there is none.
pub fn browser_tools_name(os: &str, arch: &str) -> std::result::Result<String, String> {
    let arch = match arch {
        "x86_64" | "amd64" => "x86_64",
        "aarch64" | "arm64" => "aarch64",
        other => return Err(format!("its architecture, {other}, has no browser tools package")),
    };
    match os {
        "Linux" | "linux" => Ok(format!("yori-browser-tools-linux-{arch}.tar.zst")),
        "Darwin" | "macos" if arch == "aarch64" => Ok("yori-browser-tools-macos-aarch64.tar.zst".into()),
        "Darwin" | "macos" => Err("an Intel Mac has no browser tools package".into()),
        other => Err(format!("it runs {other}, which has no browser tools package")),
    }
}

#[cfg(test)]
mod tests;
