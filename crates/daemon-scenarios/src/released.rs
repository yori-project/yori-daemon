//! A published release of Yori, run beside this build: what this
//! build's relay and machines must keep working with. It is fetched once into
//! the cache by the runs' fetcher ([`crate::fetching`]), from the published
//! releases, and checked against the key built into `yori-release` each time it
//! is used. It is never checked against a stand-in key, so a scenario that
//! passes ran the release people have. Where no release runs (another system),
//! the scenario is skipped, saying so.

mod relay;

pub use relay::ReleasedRelay;

use anyhow::{Context as _, Result};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use yori_relay_client::{Event, Events};
use yori_release::{Program, Which};
use yori_scenario::fetching::{self, Fetched, Source, Wanted};
use yori_scenario::{CHECK_TIMEOUT, Skipped};

/// A release's `yori`, fetched and checked.
pub struct Released {
    /// Its signed list, as checked, and the files fetched with it.
    fetched: Fetched,
    yori: PathBuf,
}

/// How many hex digits of a commit `yori --version` shows, as `git
/// rev-parse --short=7` says it.
const SHORT_COMMIT: usize = 7;

impl Released {
    /// Release `version`'s `yori` for this system: from the cache when it is
    /// there and still matches the signed list, else fetched.
    pub async fn fetched(version: &str) -> Result<Released> {
        Released::fetched_as(Which::Version(version.into()), &[]).await
    }

    /// Release `version`'s `yori` for this system, and its static Linux
    /// build for a server of this host's architecture, which its `yori
    /// connect` sends one: from the cache when they are there and still
    /// match the signed list, else fetched.
    pub async fn fetched_with_its_server_build(version: &str) -> Result<Released> {
        let server = yori_release::build_name("linux", std::env::consts::ARCH)
            .map_err(|why| Skipped::new(&format!("no release of Yori runs on a server here: {why}")))?;
        Released::fetched_as(Which::Version(version.into()), &[server]).await
    }

    /// The latest release's `yori` for this system, as the signed list of
    /// the published releases says it: from the cache when it is there and
    /// still matches, else fetched.
    pub async fn latest() -> Result<Released> {
        Released::fetched_as(Which::Latest, &[]).await
    }

    /// The release `which` names: its `yori` for this system, and `more` of
    /// its files.
    async fn fetched_as(which: Which, more: &[String]) -> Result<Released> {
        let name = yori_release::build_name(std::env::consts::OS, std::env::consts::ARCH)
            .map_err(|why| Skipped::new(&format!("no release of Yori runs here: {why}")))?;
        let mut files = vec![name.clone()];
        files.extend(more.iter().filter(|more| **more != name).cloned());
        let wanted = Wanted { program: Program::Yori, which, files };
        let cache = fetching::cache_of(Program::Yori)?;
        let fetched = fetching::fetched(&Source::published(Program::Yori)?, &cache, &wanted).await?;
        let yori = fetched.file(&name).context("the fetcher kept no file asked for")?.to_path_buf();
        tokio::fs::set_permissions(&yori, std::fs::Permissions::from_mode(0o755)).await?;
        Ok(Released { fetched, yori })
    }

    /// Its `yori`, for a machine to run as its daemon
    /// (`MachineBuilder::running`).
    pub fn yori(&self) -> &Path {
        &self.yori
    }

    /// This release's `yori`, run with `home` as its only home and nothing of
    /// the harness's environment.
    fn yori_in(&self, home: &Path) -> tokio::process::Command {
        let mut yori = tokio::process::Command::new(&self.yori);
        yori.env_clear()
            .env("YORI_HOME", home)
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin")
            .current_dir(home)
            .stdin(std::process::Stdio::null());
        yori
    }

    /// Its version (`0.4.38`).
    pub fn version(&self) -> &str {
        &self.fetched.sums.version
    }

    /// Its signed list and the files fetched with it, for the run's release
    /// host to serve (`RunReleaseHost::serves`).
    pub fn its_files(&self) -> &Fetched {
        &self.fetched
    }

    /// What its `yori --version` says after `yori `: its version and its
    /// commit, shortened (`0.4.38 (1a2b3c4)`).
    pub fn version_line(&self) -> String {
        format!("{} ({})", self.version(), self.short_commit())
    }

    /// The commit it was built from, as its signed list names it, shortened
    /// as its versions show it (`1a2b3c4`).
    pub fn short_commit(&self) -> &str {
        let commit = &self.fetched.sums.commit;
        commit.get(..SHORT_COMMIT).unwrap_or(commit)
    }
}

/// The next of `events`, within a check's time.
async fn next_event(events: &mut Events) -> Result<Event> {
    let next = tokio::time::timeout(CHECK_TIMEOUT, events.next()).await.context("nothing came in time")?;
    next.context("the connection to the relay ended")
}
