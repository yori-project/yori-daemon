//! The build a server gets: this machine's static Linux build or its own
//! binary, or a release's, read and hashed before anything is sent.

use super::remote;
use super::remote::build::Build;
use super::remote::probe::Facts;
use anyhow::{Context as _, Result, bail};
use sha2::{Digest as _, Sha256};
use std::path::PathBuf;
use yori_net::name::shown_lines as shown;

/// The build a server gets, as it is sent.
pub(super) struct Sending {
    pub(super) from: From,
    pub(super) sha: String,
    /// Its version and build, as `yori holders` would say it (`0.1.0 (build …)`),
    /// or a release's version (`0.2.0 (a1b2c3d)`).
    pub(super) build: String,
}

/// Where the server's build comes from.
pub(super) enum From {
    /// This machine sends this file, of this size.
    Copy(PathBuf, u64),
    /// The server fetches it from a release, at this
    /// address, with this (`curl` or `wget`); its SHA-256 is the release's
    /// signed one.
    Fetch { url: String, with: String },
}

/// The build the server gets: a release's, when this yori is one, else
/// the build here for its system, read and hashed. An `Err` says nothing
/// was changed.
pub(super) async fn for_server(facts: &Facts, dest: &str) -> Result<Sending> {
    let Some(version) = crate::release::ours() else {
        let build = remote::build::build_for(&facts.os, &facts.arch, std::env::consts::OS, std::env::consts::ARCH)
            .map_err(|why| anyhow::anyhow!("nothing was changed on {dest}: {}", shown(&why)))?;
        return sending(&build).await;
    };
    from_release(&version, facts)
        .await
        .map_err(|e| anyhow::anyhow!("nothing was changed on {dest}: {}", shown(&format!("{e:#}"))))
}

/// The build a server gets, read and hashed.
async fn sending(build: &Build) -> Result<Sending> {
    let path = match build {
        Build::Linux(arch) => {
            let path = remote::build::servers_folder()?.join(format!("linux-{arch}")).join("yori");
            if !path.is_file() {
                bail!(
                    "nothing was changed: there is no static Linux build for {arch} here ({} is missing). \
                     `just server-builds` makes them",
                    path.display()
                );
            }
            path
        }
        Build::ThisOne => std::env::current_exe().context("finding this yori")?,
    };
    let reading = path.clone();
    let linux = matches!(build, Build::Linux(_));
    tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(&reading).with_context(|| format!("reading {}", reading.display()))?;
        // A server matches this machine: a static build left
        // from another checkout is refused, not installed (what put a
        // protocol this app can't speak on a server).
        if linux && !says_version(&bytes, yori_version::stamped!()) {
            bail!(
                "nothing was changed: {} is another version than this yori ({}). `just server-builds` makes \
                 one of this version",
                reading.display(),
                yori_version::Version::parse(yori_version::stamped!()).shown()
            );
        }
        let sha = hex(&Sha256::digest(&bytes));
        let build = yori_daemon::version::build_of(&reading)?.to_string();
        Ok(Sending { sha, build, from: From::Copy(reading, bytes.len() as u64) })
    })
    .await
    .context("reading the build to send")?
}

/// The build of release `version` for the server: its
/// signed list checked here (and refused when the release isn't whole), then fetched there (with `curl` or `wget`),
/// else, with neither there, fetched and checked here and copied over.
async fn from_release(version: &str, facts: &Facts) -> Result<Sending> {
    use crate::release;
    use yori_release::Which;
    let name = yori_release::build_name(&facts.os, &facts.arch).map_err(anyhow::Error::msg)?;
    let which = Which::Version(version.to_string());
    let cache = remote::build::servers_folder()?.join(format!("release-{version}"));
    tokio::fs::create_dir_all(&cache).await.with_context(|| format!("making {}", cache.display()))?;
    let sums = release::fetch_sums(&which, &cache, release::Purpose::Install).await?;
    let sha = sums.sha(&name).with_context(|| format!("release {version} has no {name}"))?.to_string();
    let commit: String = sums.commit.chars().take(7).collect();
    let build = yori_version::Version { release: version, commit: Some(&commit), released: true }.shown();
    let from = match &facts.fetcher {
        Some(with) => From::Fetch { url: which.url(&release::releases(), &name), with: with.clone() },
        None => {
            let path = release::fetch_file(&sums, &name, &cache).await?;
            let bytes = tokio::fs::metadata(&path).await?.len();
            From::Copy(path, bytes)
        }
    };
    Ok(Sending { from, sha, build })
}

/// Whether a build's bytes hold `version` (`0.2.0+a1b2c3d.local`), as
/// every build holds its own ([`yori_version::stamped!`]): a build for
/// another system can't be asked.
fn says_version(bytes: &[u8], version: &str) -> bool {
    let v = version.as_bytes();
    !v.is_empty() && bytes.windows(v.len()).any(|w| w == v)
}

/// `23.4 MB`.
pub(super) fn size(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A random name for the copy while it travels.
pub(super) fn random_tag() -> Result<String> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("no random numbers: {e}"))?;
    Ok(hex(&bytes))
}
