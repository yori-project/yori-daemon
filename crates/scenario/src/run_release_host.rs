//! The run's release host: a web server on loopback that
//! every process the run starts for a machine is pointed at
//! (`YORI_RELEASES`), so nothing of the run reaches the real releases' host
//! after the runner's own fetch. It serves the releases the end's runner
//! fetched and checked ([`ServedReleases`]), laid out as the releases' host
//! lays them out: each signed list, its signature and the files fetched,
//! under `download/v<version>/`, and the latest under `latest/download/` once
//! a story publishes it. A release build checks what it fetches with the key
//! built into it, so the release checks itself.

use crate::Machine;
use crate::fetching::Fetched;
use crate::release_serving::Serving;
use crate::transcript::Steps;
use anyhow::{Context as _, Result};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use yori_proto::release::ReleaseVersion;
use yori_release::{SIGNATURE, SUMS};

/// Who is recorded as acting, in the story.
const WHO: &str = "the run's release host";

/// Where the latest release's files are.
const LATEST: &str = "latest/download";

/// The releases an end's runner fetched for its runs, which every run's
/// release host serves.
#[derive(Default)]
pub struct ServedReleases {
    /// The release of the `yori` the runs use, when that `yori` is a
    /// released build: a released `yori connect` sends a server this
    /// release's build, from the run's host.
    pub own: Option<Fetched>,
    /// The latest release (or the one named instead), which an update in a
    /// story installs (S-120).
    pub latest: Option<Fetched>,
}

/// What this process's runs serve, once its runner said.
static SERVED: OnceLock<ServedReleases> = OnceLock::new();

/// Serve `releases` from every run's release host from now on in this
/// process, as an end's runner fetched them before its runs. The first call
/// wins; with none, a run's host serves nothing.
pub fn serve_releases(releases: ServedReleases) {
    let _ = SERVED.set(releases);
}

/// What this process's runs serve: nothing until a runner said.
pub(crate) fn served() -> &'static ServedReleases {
    SERVED.get_or_init(ServedReleases::default)
}

/// A run's release host. Cheap to clone; it stops serving when the last
/// clone is dropped.
#[derive(Clone)]
pub struct RunReleaseHost(Arc<Inner>);

struct Inner {
    /// What it serves: links to the cached files, laid out as their
    /// addresses.
    root: PathBuf,
    serving: Serving,
    steps: Arc<Steps>,
}

impl RunReleaseHost {
    /// A host for the run whose scratch folder for it is `root`, serving
    /// the releases this process's runner fetched, each under its version.
    pub(crate) async fn start(root: PathBuf, steps: Arc<Steps>) -> Result<RunReleaseHost> {
        let served = served();
        // The two may be one release, each with files of its own.
        for release in served.own.iter().chain(&served.latest) {
            linked(release.folder(), release.names(), &root.join(format!("download/v{}", release.sums.version)))?;
        }
        tokio::fs::create_dir_all(&root).await?;
        let serving = Serving::start(root.clone()).await?;
        Ok(RunReleaseHost(Arc::new(Inner { root, serving, steps })))
    }

    /// What a `yori` of `machine` is given as `YORI_RELEASES`.
    pub(crate) fn releases_for(&self, machine: &str) -> String {
        self.0.serving.releases_for(machine)
    }

    /// It serves `release` too, one a story fetched and checked, as the
    /// releases' host serves every published release: under its version,
    /// where a `yori` of that release fetches its files from (its `yori
    /// connect`, the build it sends a server).
    pub async fn serves(&self, release: &Fetched) -> Result<()> {
        let what = format!("serves release {} ({})", release.sums.version, short(&release.sums.commit));
        let (folder, names) = (release.folder().to_path_buf(), release.names().map(str::to_string).collect::<Vec<_>>());
        let at = self.0.root.join(format!("download/v{}", release.sums.version));
        let linking = async {
            tokio::task::spawn_blocking(move || linked(&folder, names.iter().map(String::as_str), &at)).await?
        };
        self.0.steps.record(WHO, what, linking).await
    }

    /// The latest release the runner fetched becomes this host's latest,
    /// as the releases' host shows a release once it is published. Its
    /// version.
    pub async fn publishes_the_latest_release(&self) -> Result<String> {
        let latest = latest_release();
        let what = match &latest {
            Ok(release) => format!(
                "publishes release {} ({}), the latest the runner fetched, signed with the release key",
                release.sums.version,
                short(&release.sums.commit)
            ),
            Err(_) => "publishes the latest release the runner fetched".to_string(),
        };
        let publishing = async {
            let release = latest?;
            let root = self.0.root.clone();
            tokio::task::spawn_blocking(move || {
                let new = root.join("latest/.download-new");
                linked(release.folder(), release.names(), &new)?;
                std::fs::rename(&new, root.join(LATEST)).context("making the release the latest")
            })
            .await??;
            Ok(release.sums.version.clone())
        };
        self.0.steps.record(WHO, what, publishing).await
    }
}

/// A commit as a version shows it: its first 7 digits.
fn short(commit: &str) -> &str {
    commit.get(..7).unwrap_or(commit)
}

/// The latest release this process's runner fetched, or why there is none.
pub(crate) fn latest_release() -> Result<&'static Fetched> {
    served().latest.as_ref().context(
        "the runner fetched no latest release for this run: a story that installs one runs through its end's \
         runner, which fetches it",
    )
}

/// A release's signed list, its signature and `files`, all in the cache's
/// `folder`, linked into the folder `at` under the names the release gives
/// them, beside any linked there already.
fn linked<'a>(folder: &Path, files: impl Iterator<Item = &'a str>, at: &Path) -> Result<()> {
    std::fs::create_dir_all(at).with_context(|| format!("making {}", at.display()))?;
    for name in [SUMS, SIGNATURE].into_iter().chain(files) {
        if at.join(name).exists() {
            continue;
        }
        std::os::unix::fs::symlink(folder.join(name), at.join(name))
            .with_context(|| format!("linking {name} into {}", at.display()))?;
    }
    Ok(())
}

impl Machine {
    /// Its daemon restarts onto the latest release's own `yori` for this
    /// system, as the runner fetched it, with its version stamp rewritten to
    /// an older release written as long ([`crate::release_build`]): the
    /// latest is then newer than what it runs, and an update installs the
    /// real release from the run's release host, checked with the key built
    /// into it. Before anyone joins: they would be cut off. The older
    /// version.
    pub async fn runs_the_latest_release_stamped_older(&self) -> Result<String> {
        let restarting = async {
            let (bytes, older) = stamped_older(latest_release()?).await?;
            let bin = self.new_build_of(bytes).await?;
            // An older release than the one it runs takes over all the same:
            // release order decides nothing.
            self.restart_onto(&bin, &[], &[]).await?;
            self.listened_only_on_loopback().await?;
            Ok(older)
        };
        let what = "restarts its daemon onto the latest release's yori, stamped as an older release".to_string();
        self.record_step(what, restarting).await
    }
}

/// `release`'s `yori` for this system, stamped as the release before it
/// written as long, and that version.
async fn stamped_older(release: &'static Fetched) -> Result<(Vec<u8>, String)> {
    let name = yori_release::build_name(std::env::consts::OS, std::env::consts::ARCH).map_err(anyhow::Error::msg)?;
    let build = release.file(&name).with_context(|| format!("the runner fetched no {name} of the latest release"))?;
    let version = ReleaseVersion::parse(&release.sums.version)
        .with_context(|| format!("the latest release says it is {}", release.sums.version))?;
    let older = crate::release_build::older_as_long(version)
        .with_context(|| format!("no older release is written as long as {version}"))?;
    let build = build.to_path_buf();
    let stamping = move || -> Result<Vec<u8>> {
        let holds = crate::paths::version_of(&build)?;
        let bytes = std::fs::read(&build).with_context(|| format!("reading {}", build.display()))?;
        crate::release_build::released_as(&bytes, &holds, older)
    };
    Ok((tokio::task::spawn_blocking(stamping).await??, older.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_release_served_twice_with_files_of_its_own_serves_every_file() {
        let root = std::env::temp_dir().join(format!("yori-run-release-host-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let cache = root.join("cache/0.4.38");
        std::fs::create_dir_all(&cache).unwrap();
        for name in [SUMS, SIGNATURE, "yori-linux-aarch64", "yori-macos-aarch64"] {
            std::fs::write(cache.join(name), name).unwrap();
        }
        // The run's own release with its server build, and the latest, the
        // same release, with this system's.
        let at = root.join("served/download/v0.4.38");
        linked(&cache, ["yori-linux-aarch64"].into_iter(), &at).unwrap();
        linked(&cache, ["yori-macos-aarch64"].into_iter(), &at).unwrap();
        for name in [SUMS, SIGNATURE, "yori-linux-aarch64", "yori-macos-aarch64"] {
            assert_eq!(std::fs::read_to_string(at.join(name)).unwrap(), name, "{name} is served");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
