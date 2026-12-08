//! The static Linux build a server is given. A local `yori connect` sends its
//! servers folder's build, of its own version alone: one made once for the
//! run (or of the commit the run's `yori` says), or the one
//! `YORI_SERVER_BUILD` names, placed there. A released one sends its
//! release's, fetched from the run's release host.

use crate::end_hooks::MakesServerBuild;
use crate::{Machine, Scenario, paths};
use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};

/// `linux-x86_64/yori`: where the static build for a server of this
/// host's architecture goes, in a home's servers folder.
fn servers_entry() -> String {
    format!("linux-{}/yori", std::env::consts::ARCH)
}

/// The static build in `home`'s servers folder (`yori connect` reads it
/// from there, as `$HOME/.local/share/yori/servers`).
fn server_build_of(home: &Path) -> Result<PathBuf> {
    Ok(home.join(".local/share/yori/servers").join(servers_entry()))
}

/// Set this to the static Linux `yori` a server is given (one built for
/// this host's architecture); otherwise the runner's end makes one, if it
/// can ([`crate::EndHooks`]).
pub const SERVER_BUILD_VAR: &str = "YORI_SERVER_BUILD";

/// The one the runner's end made before its runs, which beats the end's hook.
static SERVER_BUILT: std::sync::OnceLock<std::result::Result<PathBuf, String>> = std::sync::OnceLock::new();

/// Use this static build (or, when it couldn't be built, say why) from now
/// on in this process, as an end's runner made it before its runs. The first
/// call wins.
pub fn use_server_build(built: std::result::Result<PathBuf, String>) {
    let _ = SERVER_BUILT.set(built);
}

/// The version every static Linux build a server is given in this run
/// says: under a local `yori`, that `yori`'s ([`paths::yori_version`]), as
/// [`server_build`] holds each build to it and `yori connect` sends a
/// server no other; under a released one, its release's, of
/// the commit the release's signed list names, whatever the laptop's build
/// ([`released_server_build`]). What an end that can't read a daemon's own
/// name for a build checks an installed server's daemon says.
pub async fn server_build_version() -> Result<String> {
    match released_server_build().await? {
        Some((_, version)) => Ok(version),
        None => paths::yori_version().await,
    }
}

/// The static Linux build `laptop`'s `yori connect` sends a server: under a
/// released `yori`, its release's, as the runner fetched it and the run's
/// release host serves it; under a local one, its servers folder's.
pub(super) async fn sent_server_build(laptop: &Machine) -> Result<PathBuf> {
    match released_server_build().await? {
        Some((build, _)) => Ok(build),
        None => server_build_of(laptop.home()),
    }
}

/// Under a released `yori` (its `--version` reads as released), the static
/// Linux build of its release for this host's architecture, which its `yori
/// connect` fetches from the run's release host and sends a server, and the
/// version that build says: its release, and the commit its signed list
/// names. None under a local `yori`.
async fn released_server_build() -> Result<Option<(PathBuf, String)>> {
    let held = paths::yori_version().await?;
    let runs = yori_version::Version::parse(&held);
    if !runs.released {
        return Ok(None);
    }
    let name = yori_release::build_name("linux", std::env::consts::ARCH).map_err(anyhow::Error::msg)?;
    let release = crate::run_release_host::served().own.as_ref().filter(|r| r.sums.version == runs.release);
    let build = release.and_then(|r| Some((r, r.file(&name)?))).with_context(|| {
        format!(
            "the yori this run uses is release {}, and the runner fetched no {name} of it for the run's release host \
             to serve: run it through its end's runner, which fetches it when a scenario reaches a server",
            runs.release
        )
    })?;
    let (release, file) = build;
    let commit: String = release.sums.commit.chars().take(7).collect();
    Ok(Some((file.to_path_buf(), format!("{}+{commit}", release.sums.version))))
}

/// The static Linux build of this code for this host's architecture that
/// says the version of the `yori` this run uses (read from that binary now,
/// [`paths::yori_version`]: `yori connect` sends no other).
pub(crate) async fn server_build() -> Result<PathBuf> {
    let version = server_build_version().await?;
    let named = std::env::var_os(SERVER_BUILD_VAR).map(PathBuf::from);
    let make = crate::end_hooks::end_hooks()?.server_build;
    tokio::task::spawn_blocking(move || server_build_saying(named.as_deref(), &version, make)).await?
}

/// The static Linux build that says `version`: `named`, the one
/// `YORI_SERVER_BUILD` names, which must say it; else the runner's when it
/// does; else one `make` (the end's [`crate::EndHooks`] `server_build`)
/// makes now. With neither `named` nor `make`, as on the app's end with the
/// variable unset, there is none. Blocking: it may run a build.
fn server_build_saying(named: Option<&Path>, version: &str, make: Option<MakesServerBuild>) -> Result<PathBuf> {
    if let Some(bin) = named {
        return named_server_build(bin, version);
    }
    match SERVER_BUILT.get() {
        Some(Ok(bin)) if says_version(bin, version) => return Ok(bin.clone()),
        Some(Err(why)) => bail!("{why}"),
        _ => {}
    }
    let Some(make) = make else {
        bail!(
            "{SERVER_BUILD_VAR} is unset, and this end makes no static Linux build of yori for servers: set it to \
             one that says version {version}, the yori this run uses"
        )
    };
    // Getting yori ready, not the story: left out of the run's budget.
    let _preparing = crate::machine::Preparing::begin();
    let built = make(version);
    use_server_build(built.clone());
    built.map_err(|why| anyhow::anyhow!("{why}"))
}

/// `bin`, which `YORI_SERVER_BUILD` names, if it is a file that says
/// `version`: `yori connect` would send a server no other.
fn named_server_build(bin: &Path, version: &str) -> Result<PathBuf> {
    if !bin.is_file() {
        bail!("{SERVER_BUILD_VAR} is {}, which isn't a file", bin.display());
    }
    if !says_version(bin, version) {
        bail!(
            "{SERVER_BUILD_VAR} is {}, which doesn't say version {version}, the yori this run uses: `yori connect` \
             would send a server no other build",
            bin.display()
        );
    }
    Ok(bin.to_path_buf())
}

/// Whether a run of `scenarios` here gives a server a static Linux build:
/// one of them reaches a server (tagged `ssh`) and Docker answers here.
/// Without Docker such a scenario stops before any server is made, so a
/// build would go unused. Blocking: it asks Docker.
pub fn server_build_wanted(scenarios: &[&'static Scenario]) -> bool {
    reaches_servers(scenarios) && docker_answers_now()
}

/// Whether one of `scenarios` reaches a server: it is tagged `ssh`.
pub fn reaches_servers(scenarios: &[&'static Scenario]) -> bool {
    scenarios.iter().any(|s| s.tags.contains(&"ssh"))
}

/// Docker answers here: its daemon says its version. Blocking.
fn docker_answers_now() -> bool {
    std::process::Command::new("docker")
        .args(["version", "--format", "{{.Server.Version}}"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Whether the build at `bin` holds `version` (`0.4.11+0ae30c8.local`),
/// as `yori connect` checks a server build before it sends it.
pub fn says_version(bin: &Path, version: &str) -> bool {
    let v = version.as_bytes();
    !v.is_empty() && std::fs::read(bin).is_ok_and(|bytes| bytes.windows(v.len()).any(|w| w == v))
}

impl Machine {
    /// `just server-builds` has run here: the static Linux build for this
    /// host's architecture (the server's) is in its home's servers folder
    /// (`~/.local/share/yori/servers/linux-<arch>/yori`), a build of this
    /// code that says the version of the `yori` this run uses
    /// ([`server_build`]). The step says how long it took: a build of an
    /// earlier commit is built again here, inside the run, which takes a
    /// minute and more on a busy machine (the runner builds it before it
    /// runs a scenario tagged `ssh`, so there it takes no time). Under a
    /// released `yori`, which sends its release's build and ignores the
    /// servers folder, nothing is placed: it fetches that build from the
    /// run's release host.
    pub async fn has_the_server_builds(&self) -> Result<()> {
        match released_server_build().await {
            Ok(None) => self.places_the_server_build().await,
            Ok(Some((_, version))) => self.fetches_releases_from_the_run(&version),
            Err(e) => self.record_now("has the static Linux build for servers".to_string(), Err(e)),
        }
    }

    /// Under a released `yori`: it fetches its release's static Linux build
    /// for servers, of `version`, from the run's release host, which every
    /// process of its is pointed at.
    fn fetches_releases_from_the_run(&self, version: &str) -> Result<()> {
        let what = format!("fetches the static Linux build for servers of {version} from the run's release host");
        let pointed = match self.releases_env() {
            Some(_) => Ok(()),
            None => Err(anyhow::anyhow!("{} isn't pointed at the run's release host", self.name())),
        };
        self.record_now(what, pointed)
    }

    /// Under a local `yori`: its servers folder has the build.
    async fn places_the_server_build(&self) -> Result<()> {
        let what = format!("has the static Linux build for servers ({})", servers_entry());
        let placing = async {
            let from = server_build().await?;
            let to = server_build_of(self.home())?;
            tokio::task::spawn_blocking(move || {
                let bytes = std::fs::read(&from).with_context(|| format!("reading {}", from.display()))?;
                crate::machine::write_executable(&to, &bytes)
            })
            .await?
        };
        self.record_step(what, placing).await
    }

    /// Another file as its static Linux build for servers, whatever it is
    /// (a harness test's build that fails): what `build` makes of the
    /// version the `yori` this run uses holds, read from that binary now
    /// ([`paths::yori_version`]), which a build says or `yori connect`
    /// refuses it first.
    pub async fn has_as_server_build(&self, build: impl FnOnce(&str) -> Vec<u8> + Send) -> Result<()> {
        let result = async {
            let to = server_build_of(self.home())?;
            let bytes = build(&paths::yori_version().await?);
            tokio::task::spawn_blocking(move || crate::machine::write_executable(&to, &bytes)).await?
        }
        .await;
        self.record_now(format!("has another file as its static Linux build for servers ({})", servers_entry()), result)
    }

    /// A new build of it there: another build that behaves the same (its
    /// salt one more), in place of the one it had.
    pub async fn gets_new_server_builds(&self) -> Result<()> {
        let what = format!("gets a new static Linux build for servers ({})", servers_entry());
        let result = async {
            let at = server_build_of(self.home())?;
            tokio::task::spawn_blocking(move || {
                let bytes = std::fs::read(&at).with_context(|| format!("reading {}", at.display()))?;
                let salted = crate::machine::salted_again(&bytes, &at)?;
                std::fs::remove_file(&at)?;
                crate::machine::write_executable(&at, &salted)
            })
            .await?
        }
        .await;
        self.record_now(what, result)
    }
}

#[cfg(test)]
mod tests;
