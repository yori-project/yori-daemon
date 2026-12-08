//! A program a run takes from a release when no variable names a build of
//! it: which release, and which of its files, as data from the end; fetched
//! and checked by the core's fetcher ([`crate::fetching`]) before any run.

use crate::fetching::{self, Fetched, Source, Wanted};
use anyhow::{Context as _, Result, anyhow};
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use yori_release::Which;

/// Which of a program's releases a run takes, and the file of it this
/// system runs.
#[derive(Clone, Copy)]
pub struct Release {
    /// The variable that names a release to take (`YORI_DAEMON_RELEASE`):
    /// unset, the latest.
    pub named_by: &'static str,
    /// The program its signature names (a joint release's `yori`, the
    /// relay's own `yori-relay`), whose releases it is fetched from.
    pub signed_as: yori_release::Program,
    /// The file of a release this system runs (`yori-macos-aarch64`), or
    /// why no release runs here.
    pub file: fn() -> std::result::Result<String, String>,
}

impl Release {
    /// The relay program's, `yori-relay`'s: the release `YORI_RELAY_RELEASE`
    /// names, else the latest, of the relay's own releases, signed as
    /// `yori-relay`'s, its builds named as `yori`'s with the relay's name.
    pub fn relay() -> Release {
        Release {
            named_by: "YORI_RELAY_RELEASE",
            signed_as: yori_release::Program::YoriRelay,
            file: || {
                yori_release::build_name(std::env::consts::OS, std::env::consts::ARCH)
                    .map(|yori| yori.replacen("yori", "yori-relay", 1))
            },
        }
    }

    /// The release its variable names, else the latest.
    pub fn which(&self) -> Result<Which> {
        let named = std::env::var(self.named_by).ok().filter(|v| !v.is_empty());
        Which::parse(named.as_deref()).with_context(|| format!("{} names no release", self.named_by))
    }

    /// Release `which` of it, with `files`, fetched into the cache and
    /// checked with the release key, or taken from the cache where it still
    /// checks. Blocking: it runs on a runtime of its own.
    pub fn fetched(&self, which: &Which, files: Vec<String>) -> Result<Fetched> {
        let wanted = Wanted { program: self.signed_as, which: which.clone(), files };
        let cache = fetching::cache_of(self.signed_as)?;
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let fetched =
            runtime.block_on(async { fetching::fetched(&Source::published(self.signed_as)?, &cache, &wanted).await });
        fetched.with_context(|| format!("{} of {}'s releases couldn't be had", which.shown(), self.signed_as.name()))
    }

    /// This system's file of the release its variable names (else the
    /// latest's), fetched and checked, ready to run: its path, and the
    /// release.
    pub(super) fn program(&self) -> Result<(PathBuf, Fetched)> {
        let file = (self.file)().map_err(|why| anyhow!("no release runs here: {why}"))?;
        let fetched = self.fetched(&self.which()?, vec![file.clone()])?;
        let path = fetched.file(&file).context("the fetcher kept no file asked for")?.to_path_buf();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .with_context(|| format!("making {} executable", path.display()))?;
        Ok((path, fetched))
    }

    /// Where a program fetched now comes from, as a run's report says it.
    pub(super) fn said(&self) -> String {
        match std::env::var_os(self.named_by).filter(|v| !v.is_empty()) {
            Some(_) => format!("fetched: the release {} names", self.named_by),
            None => "fetched: the latest release".to_string(),
        }
    }
}
