//! A stand-in for the place releases are published: a
//! web server on loopback that a machine's daemon is pointed at
//! (`YORI_RELEASES`, with `YORI_RELEASE_KEY`, which only a debug build
//! takes), serving the latest release's checksum list and its signature,
//! and counting what each machine asks it for.
//!
//! A daemon's check fetches only those two files, so that is all its
//! releases are: no build is published, and nothing can be installed from
//! them (S-098 to S-100 install from a folder of their own). A story that
//! installs a release does it from the real one, served by the run's own
//! release host ([`crate::RunReleaseHost`]).

use crate::machine::NEVER_CHECKS;
use crate::release_serving::Serving;
use crate::transcript::Steps;
use crate::{Machine, World, paths};
use anyhow::{Context as _, Result, anyhow, bail};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use yori_proto::release::ReleaseVersion;

/// Who is recorded as acting, in the story.
const WHO: &str = "the release host";

/// The checksum list, as a check asks for the latest release's.
const SUMS: &str = "latest/download/SHA256SUMS";

/// Its signature.
const SIGNATURE: &str = "latest/download/SHA256SUMS.minisig";

/// A stand-in release host. Cheap to clone; it stops serving when the
/// last clone is dropped.
#[derive(Clone)]
pub struct ReleaseHost(Arc<Inner>);

struct Inner {
    /// What it serves: the published files, laid out as their addresses.
    root: PathBuf,
    serving: Serving,
    /// The key its releases are signed with, and machines are given.
    signer: minisign::KeyPair,
    /// The newest version published so far: the next is one patch on.
    newest: Mutex<ReleaseVersion>,
    steps: Arc<Steps>,
}

impl World {
    /// A stand-in release host for this run, with nothing published yet.
    pub async fn release_host(&self) -> Result<ReleaseHost> {
        let steps = self.steps();
        let root = self.root().join("releases");
        let starting = async {
            tokio::fs::create_dir_all(&root).await?;
            let serving = Serving::start(root.clone()).await?;
            let signer = minisign::KeyPair::generate_unencrypted_keypair().map_err(|e| anyhow!("{e}"))?;
            let runs = paths::yori_version().await?;
            let newest = ReleaseVersion::parse(&runs).with_context(|| format!("yori says it is {runs:?}"))?;
            let inner = Inner { root, serving, signer, newest: Mutex::new(newest), steps: steps.clone() };
            Ok(ReleaseHost(Arc::new(inner)))
        };
        steps.record(WHO, "starts, with no release published".to_string(), starting).await
    }
}

impl ReleaseHost {
    /// A release one patch newer than any so far (the first: than the
    /// `yori` this run uses) becomes the latest, signed by the key every
    /// machine pointed here is given. Its version.
    pub async fn publishes_a_newer_release(&self) -> Result<String> {
        let version = self.next_version();
        let what = format!("publishes release {version}, signed");
        let sk = self.0.signer.sk.clone();
        self.0.steps.record(WHO, what, async { self.publish(version, &sk).await }).await
    }

    /// As [`ReleaseHost::publishes_a_newer_release`], but signed by a key
    /// no machine was given.
    pub async fn publishes_a_release_signed_by_another_key(&self) -> Result<String> {
        let version = self.next_version();
        let what = format!("publishes release {version}, signed by another key");
        let other = minisign::KeyPair::generate_unencrypted_keypair().map_err(|e| anyhow!("{e}"))?;
        self.0.steps.record(WHO, what, async { self.publish(version, &other.sk).await }).await
    }

    /// `machine`'s daemon finishes a check begun after now: it asks for
    /// the checksum list twice more (it checks one at a time, so by the
    /// second ask it has acted on what the first check found).
    pub async fn is_checked_again_by(&self, machine: &Machine) -> Result<()> {
        let what = format!("is asked for the latest release twice more by {}", machine.name());
        let before = self.asks_of(machine.name());
        let within = yori_proto::timers::get().release_check * 2 + crate::CHECK_TIMEOUT;
        let twice_more = || async { (self.asks_of(machine.name()) >= before + 2).then_some(()).ok_or(()) };
        let waiting = async {
            let waited = crate::wait::poll(within, twice_more).await;
            waited
                .map_err(|()| anyhow!("{} asked {} more times", machine.name(), self.asks_of(machine.name()) - before))
        };
        self.0.steps.record(WHO, what, waiting).await
    }

    /// `machine`'s daemon has never asked this host for anything. Checks
    /// at once: put it after checks its daemon would have made by then.
    pub fn was_never_asked_by(&self, machine: &Machine) -> Result<()> {
        let asked = self.0.serving.asked_by(machine.name());
        let result = match asked.is_empty() {
            true => Ok(()),
            false => Err(anyhow!("{} asked it for {asked:?}", machine.name())),
        };
        self.0.steps.record_now(WHO, format!("was never asked anything by {}", machine.name()), result)
    }

    /// What a `yori` of `machine` is given to fetch releases from here and
    /// check them with this host's key.
    fn env_for(&self, machine: &str) -> Result<[(&'static str, String); 2]> {
        let key = self.0.signer.pk.to_box().map_err(|e| anyhow!("{e}"))?.into_string();
        let key = key.lines().nth(1).context("a public key's second line")?.to_string();
        Ok([("YORI_RELEASES", self.0.serving.releases_for(machine)), ("YORI_RELEASE_KEY", key)])
    }

    fn next_version(&self) -> ReleaseVersion {
        let mut newest = self.0.newest.lock().unwrap();
        newest.patch += 1;
        *newest
    }

    /// How many times `machine` has asked for the checksum list.
    fn asks_of(&self, machine: &str) -> usize {
        self.0.serving.asks_of(machine, SUMS)
    }

    /// Make `version` the latest release, its list signed with `sk`. A
    /// check fetches no build: the list names every file of a joint
    /// release, none of which is here.
    async fn publish(&self, version: ReleaseVersion, sk: &minisign::SecretKey) -> Result<String> {
        let sums: String = yori_release::JOINT.iter().map(|name| format!("{}  {name}\n", "0".repeat(64))).collect();
        let comment = format!("yori {version} 0000000");
        let signature = minisign::sign(None, sk, sums.as_bytes(), Some(&comment), None)
            .map_err(|e| anyhow!("signing: {e}"))?
            .into_string();
        for (file, text) in [(SUMS, sums.as_str()), (SIGNATURE, signature.as_str())] {
            let to = self.0.root.join(file);
            tokio::fs::create_dir_all(to.parent().context("a published file's folder")?).await?;
            // In one rename: a check never reads half a file.
            let new = to.with_extension("new");
            tokio::fs::write(&new, text).await?;
            tokio::fs::rename(&new, &to).await?;
        }
        Ok(version.to_string())
    }
}
impl Machine {
    /// Its daemon restarts (onto a new build of its own) looking for
    /// releases at `host`, checked with the host's key. Before anyone
    /// joins: they would be cut off.
    pub async fn looks_for_releases_at(&self, host: &ReleaseHost) -> Result<()> {
        let what = "restarts its daemon looking for releases at the stand-in host".to_string();
        let restarting = async {
            let env = host.env_for(self.name())?;
            let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
            self.restart_onto_new_build(&env).await?;
            self.listened_only_on_loopback().await
        };
        self.record_step(what, restarting).await
    }

    /// The update to release `to` its daemon was asked for has ended, and
    /// the harness takes on the daemon it restarted onto: other machines
    /// reach it again where it listens now.
    pub async fn is_updated_and_reached_again(&self, to: &str) -> Result<()> {
        self.finishes_updating(to).await?;
        self.takes_on_its_restarted_daemon().await?;
        self.record_step("is reached again where its new daemon listens".to_string(), self.reached_again()).await
    }

    /// Its `config.toml` says `check_for_updates = <check>` from its
    /// daemon's next start (the harness writes `false` for every machine).
    pub async fn sets_check_for_updates(&self, check: bool) -> Result<()> {
        let what = format!("sets check_for_updates = {check} in its config.toml");
        let path = self.home().join(crate::paths::SETTINGS_FILE);
        let writing = async {
            let was = tokio::fs::read_to_string(&path).await.with_context(|| format!("reading {}", path.display()))?;
            if !was.contains(NEVER_CHECKS) {
                bail!("{} doesn't say {NEVER_CHECKS:?} as the harness wrote it", path.display());
            }
            tokio::fs::write(&path, was.replace(NEVER_CHECKS, &format!("check_for_updates = {check}"))).await?;
            Ok(())
        };
        self.record_step(what, writing).await
    }
}
