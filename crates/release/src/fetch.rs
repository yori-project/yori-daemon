//! Fetching and hashing release files (`curl`, falling back to `wget`).

use crate::{Program, SIGNATURE, SUMS, Sums, Which, checked, decoded};
use anyhow::{Context as _, Result, bail};
use sha2::{Digest as _, Sha256};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use yori_net::name::shown_lines;

use minisign_verify::PublicKey;

/// The longest a fetch may take.
const FETCH_SECONDS: u32 = 300;
/// Maximum duration for a resumable large download.
const RESUMABLE_SECONDS: u32 = 600;
/// Stall limit for resumable large downloads (seconds with <1 B/s).
const STALL_SECONDS: u32 = 30;
/// Where the latest release's signature is put while its version is read.
pub(crate) const LATEST_SIGNATURE: &str = "latest.SHA256SUMS.minisig";

/// Fetch `url` into `to` with `curl` (else `wget`), resuming an existing
/// partial file and failing if it stalls for [`STALL_SECONDS`] or exceeds
/// [`RESUMABLE_SECONDS`].
pub async fn fetch_resumable(url: &str, to: &Path) -> Result<()> {
    let stall = STALL_SECONDS.to_string();
    let max_time = RESUMABLE_SECONDS.to_string();
    let curl_args = [
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "-C",
        "-",
        "--max-time",
        &max_time,
        "--speed-time",
        &stall,
        "--speed-limit",
        "1",
    ];
    let wget_args = ["--quiet", "-c", "--read-timeout", &stall, "--timeout", &max_time];
    run_fetch(url, to, &curl_args, &wget_args, false).await
}

/// Fetch `file` resumably into `part`, checking its SHA-256 against `sums`.
/// Handles already-complete or stale `.part` files (including HTTP 416) by
/// checking SHA-256 or deleting `.part` and retrying once from byte 0.
pub async fn fetch_file_resumable(releases: &str, sums: &Sums, file: &str, part: &Path) -> Result<()> {
    let Some(want) = sums.sha(file) else {
        bail!("release {} has no {file}", sums.version);
    };
    let url = Which::Version(sums.version.clone()).url(releases, file);
    let resumed = part.exists();
    if attempt_resumable_or_match(&url, part, want, resumed).await? {
        return Ok(());
    }
    if resumed {
        fetch_resumable(&url, part).await?;
        let got = sha256_of(part).await?;
        if got == want {
            return Ok(());
        }
        let _ = tokio::fs::remove_file(part).await;
        bail!("{file} of release {} has SHA-256 {got}, not the signed {want}", sums.version);
    }
    bail!("{file} of release {} did not match signed SHA-256 {want}", sums.version);
}

async fn attempt_resumable_or_match(url: &str, part: &Path, want: &str, resumed: bool) -> Result<bool> {
    if let Err(err) = fetch_resumable(url, part).await {
        if !resumed {
            return Err(err);
        }
        if sha256_of(part).await.ok().as_deref() == Some(want) {
            return Ok(true);
        }
        let _ = tokio::fs::remove_file(part).await;
        return Ok(false);
    }
    if sha256_of(part).await? == want {
        return Ok(true);
    }
    let _ = tokio::fs::remove_file(part).await;
    Ok(false)
}

/// Fetch `url` into `to` with `curl` (else `wget`).
pub async fn fetch(url: &str, to: &Path) -> Result<()> {
    let seconds = FETCH_SECONDS.to_string();
    let curl_args = ["--fail", "--silent", "--show-error", "--location", "--max-time", &seconds];
    let wget_args = ["--quiet", "--timeout", &seconds];
    run_fetch(url, to, &curl_args, &wget_args, true).await
}

async fn run_fetch(url: &str, to: &Path, curl_args: &[&str], wget_args: &[&str], remove_on_err: bool) -> Result<()> {
    let https = url.starts_with("https://");
    let mut curl_cmd = tokio::process::Command::new("curl");
    curl_cmd.args(curl_args);
    if https {
        curl_cmd.args(["--proto", "=https", "--proto-redir", "=https"]);
    }
    let curl = curl_cmd.arg("--output").arg(to).arg("--").arg(url).stdin(Stdio::null()).output().await;
    let out = match curl {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => run_wget(url, to, wget_args, https).await?,
        Err(e) => return Err(e).context("running curl"),
    };
    if !out.status.success() {
        if remove_on_err {
            let _ = tokio::fs::remove_file(to).await;
        }
        let why = String::from_utf8_lossy(&out.stderr);
        bail!("fetching {url} failed: {}", shown_lines(why.trim()));
    }
    Ok(())
}

async fn run_wget(url: &str, to: &Path, wget_args: &[&str], https: bool) -> Result<std::process::Output> {
    let mut cmd = tokio::process::Command::new("wget");
    cmd.args(wget_args);
    if https {
        cmd.arg("--https-only");
    }
    cmd.arg("--output-document")
        .arg(to)
        .arg("--")
        .arg(url)
        .stdin(Stdio::null())
        .output()
        .await
        .context("fetching a release needs curl or wget, and neither is here")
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
/// fetches them, but by one version throughout.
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

/// The version `signature`, the latest release's, says, if it names `program`.
pub(crate) fn latest_version(program: Program, signature: &str) -> Result<String> {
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
