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

use anyhow::{Context as _, Result, bail};
use sha2::{Digest as _, Sha256};
use std::path::{Path, PathBuf};
use std::process::Stdio;

pub use minisign_verify::PublicKey;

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

/// The longest a fetch may take.
const FETCH_SECONDS: u32 = 300;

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

/// `signature`, the text of `SHA256SUMS.minisig`, read.
fn decoded(signature: &str) -> Result<minisign_verify::Signature> {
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

/// Fetch `url` into `to` with `curl` (else `wget`).
pub async fn fetch(url: &str, to: &Path) -> Result<()> {
    let seconds = FETCH_SECONDS.to_string();
    let curl = tokio::process::Command::new("curl")
        .args(["--fail", "--silent", "--show-error", "--location", "--max-time", &seconds, "--output"])
        .arg(to)
        .arg(url)
        .stdin(Stdio::null())
        .output()
        .await;
    let out = match curl {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => tokio::process::Command::new("wget")
            .args(["--quiet", "--timeout", &seconds, "--output-document"])
            .arg(to)
            .arg(url)
            .stdin(Stdio::null())
            .output()
            .await
            .context("fetching a release needs curl or wget, and neither is here")?,
        Err(e) => return Err(e).context("running curl"),
    };
    if !out.status.success() {
        let _ = tokio::fs::remove_file(to).await;
        let why = String::from_utf8_lossy(&out.stderr);
        bail!("fetching {url} failed: {}", yori_net::name::shown_lines(why.trim()));
    }
    Ok(())
}

/// Fetch a release's checksum list and signature, of the releases at
/// `releases`, into `dir`, and check them with `key` as `program`'s.
pub async fn fetch_sums(releases: &str, key: &PublicKey, program: Program, which: &Which, dir: &Path) -> Result<Sums> {
    let (sums, sig) = (dir.join(SUMS), dir.join(SIGNATURE));
    fetch(&which.url(releases, SUMS), &sums).await.with_context(|| {
        format!("couldn't fetch {} from {releases}: is it published yet? (docs/engineering/releases.md)", which.shown())
    })?;
    fetch(&which.url(releases, SIGNATURE), &sig).await?;
    let bytes = tokio::fs::read(&sums).await?;
    let signature = tokio::fs::read_to_string(&sig).await.context("reading the signature")?;
    checked(key, program, which, &bytes, &signature)
}

/// The latest release's checksum list and signature, as [`fetch_sums`]
/// fetches them, but by one version throughout: the latest's signature
/// alone first, to read the version its trusted comment says, then the
/// list and its signature by that version, checked as that version. Two
/// `latest` addresses could give a list and a signature of two releases
/// when one is published between them; this can't. The first signature
/// only picks the version: what is trusted is checked after.
pub async fn fetch_sums_pinned(releases: &str, key: &PublicKey, program: Program, dir: &Path) -> Result<Sums> {
    let latest = dir.join(LATEST_SIGNATURE);
    fetch(&Which::Latest.url(releases, SIGNATURE), &latest).await.with_context(|| {
        format!("couldn't fetch the latest release's signature from {releases}: is there a network?")
    })?;
    let said = tokio::fs::read_to_string(&latest).await.context("reading the latest release's signature")?;
    let _ = tokio::fs::remove_file(&latest).await;
    let version = latest_version(program, &said)?;
    fetch_sums(releases, key, program, &Which::Version(version), dir).await
}

/// Where the latest release's signature is put while its version is read.
const LATEST_SIGNATURE: &str = "latest.SHA256SUMS.minisig";

/// The version `signature`, the latest release's, says, if it names
/// `program`. Not yet trusted: the list of that version is checked after.
fn latest_version(program: Program, signature: &str) -> Result<String> {
    let said = decoded(signature)?.trusted_comment().to_string();
    let mut words = said.split_whitespace();
    match (words.next(), words.next()) {
        (Some(named), Some(version)) if named == program.name() => {
            Ok(Which::parse(Some(version)).map(|_| version.to_string())?)
        }
        _ => bail!("the latest release's signature doesn't say a version of {} ({said:?})", program.name()),
    }
}

/// Fetch `file` of a release (whose version `sums` says), of the releases
/// at `releases`, into `dir`, and check its SHA-256 against the list; it is
/// removed if it differs.
pub async fn fetch_file(releases: &str, sums: &Sums, file: &str, dir: &Path) -> Result<PathBuf> {
    let to = dir.join(file);
    fetch_file_as(releases, sums, file, &to).await?;
    Ok(to)
}

/// [`fetch_file`], into `to`: a name of the caller's, such as a temporary
/// one it renames into place once the file checks.
pub async fn fetch_file_as(releases: &str, sums: &Sums, file: &str, to: &Path) -> Result<()> {
    let Some(want) = sums.sha(file) else {
        bail!("release {} has no {file}", sums.version);
    };
    fetch(&Which::Version(sums.version.clone()).url(releases, file), to).await?;
    let got = sha256_of(to).await?;
    if got != want {
        let _ = tokio::fs::remove_file(to).await;
        bail!("{file} of release {} has SHA-256 {got}, not the signed {want}: nothing was installed", sums.version);
    }
    Ok(())
}

/// The SHA-256 of the file at `path`, in hex.
pub async fn sha256_of(path: &Path) -> Result<String> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<String> {
        use std::io::Read as _;
        let mut f = std::fs::File::open(&path).with_context(|| format!("reading {}", path.display()))?;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            match f.read(&mut buf)? {
                0 => break,
                n => h.update(&buf[..n]),
            }
        }
        Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
    })
    .await?
}

#[cfg(test)]
mod tests;
