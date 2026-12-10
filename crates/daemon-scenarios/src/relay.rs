//! A run's relay: the relay program, `yori-relay`, as machines
//! meet it (the run's, or a release's a run asks for beside it, started
//! by `yori-test-relay`), on loopback, at a port the OS picks, with a
//! certificate made for the run and known to the run's machines by its pin.
//! Every machine made after it has it as its home relay (`network.relay` in
//! its `config.toml`); one made before has none. Its process group is
//! guarded by the run's watchdog, and, a test having started it, it stops by
//! itself once the runner is gone.
//!
//! No link joins two machines that are to reach each other through it,
//! so the relay is the only path between them: neither ever learns an
//! address of the other, until a scenario says a link joins them
//! (`Machine::can_be_reached_on`), when they go direct
//! and the relay passes nothing between them. It can be stopped (telling
//! its machines) and started again at the same port with the same
//! certificate (a relay that restarts), given limits, and asked what it
//! carried and what it logged: its counts through its counts socket, taken
//! as they are asked, totals since it last started.

use anyhow::{Context as _, Result, bail};
use futures_util::future::BoxFuture;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use yori_net::relay::RelayAddress;
use yori_relay_client::{Failed, RelayAt};
use yori_relay_protocol::frame::ListenRefused;
use yori_relay_protocol::pin::Pin;
use yori_release::Which;
use yori_scenario::runner::Release;
use yori_scenario::{CHECK_TIMEOUT, Extension, Link, Machine, Skipped, Steps, Tracker, World, poll};
use yori_test_relay::counts::Counts;
use yori_test_relay::release::ReleaseNumber;
use yori_test_relay::{Options, TestRelay, Timer};

/// Who is recorded as acting, in the story.
const WHO: &str = "the relay";

/// How often a run's relay logs its counts: often enough for a run to
/// read them.
const COUNT_EVERY: Duration = Duration::from_millis(200);

/// How often a run's relay looks at its limits file.
const REREAD_EVERY: Duration = Duration::from_millis(100);

/// What a run's relay says, beside its counts, that names where it is: the
/// line it listens with, which names its address by design.
const LISTENING_LINE: &str = "yori-relay: listening on ";

/// A run's relay. Cheap to clone; it stops when the last clone is
/// dropped.
#[derive(Clone)]
pub struct Relay(Arc<Inner>);

mod passing;

pub use passing::Passed;

struct Inner {
    relay: Mutex<TestRelay>,
    /// Where it listens, the same each time it starts, and its pin.
    at: SocketAddr,
    pin: Pin,
    tracker: Tracker,
    steps: Arc<Steps>,
}

/// A world's own relays.
pub trait WithRelay {
    /// A relay for this run, with no limits: every machine made from now
    /// on has it as its home relay. It is the run's relay program (the
    /// build `YORI_RELAY_BIN` names, else the release `YORI_RELAY_RELEASE`
    /// names, else the latest release's).
    fn relay(&mut self) -> impl Future<Output = Result<Relay>> + Send;

    /// As [`WithRelay::relay`], but release `version` of the relay,
    /// fetched and checked as the run's is, whatever the run's relay is:
    /// for a run that needs that release beside the latest.
    fn relay_of_release(&mut self, version: &str) -> impl Future<Output = Result<Relay>> + Send;
}

impl WithRelay for World {
    async fn relay(&mut self) -> Result<Relay> {
        started(self, None, "starts on loopback, with no limits".to_string()).await
    }

    async fn relay_of_release(&mut self, version: &str) -> Result<Relay> {
        let program = relay_release(version).await?;
        let what = format!("starts on loopback, release {version} of it, with no limits");
        started(self, Some(program), what).await
    }
}

/// A relay for `w`'s run, running `program` (the run's when `None`), told
/// in the story as `what`: every machine made from now on has it as its
/// home relay.
async fn started(w: &mut World, program: Option<PathBuf>, what: String) -> Result<Relay> {
    let (steps, tracker) = (w.steps(), w.tracker()?);
    let starting = async {
        let options = Options {
            limits: Some(String::new()),
            timers: vec![(Timer::CountEvery, COUNT_EVERY), (Timer::RereadEvery, REREAD_EVERY)],
            program,
            ..Options::default()
        };
        let relay = TestRelay::try_with(options).await?;
        if let Some(pid) = relay.pid() {
            tracker.guard(pid)?;
        }
        let (at, pin) = (relay.udp_addr(), relay.pin());
        Ok(Relay(Arc::new(Inner { relay: Mutex::new(relay), at, pin, tracker, steps: steps.clone() })))
    };
    let relay = steps.record(WHO, what, starting).await?;
    w.machines_know_the_relay_as(relay.written());
    w.extension::<RunRelays>().0.push(relay.clone());
    Ok(relay)
}

/// This system's `yori-relay` of release `version`, fetched and checked
/// with the release key built in, from the cache when it still checks.
/// Where no release of the relay runs, the run is skipped, saying so.
async fn relay_release(version: &str) -> Result<PathBuf> {
    let release = Release::relay();
    let file = (release.file)().map_err(|why| Skipped::new(&format!("no release of the relay runs here: {why}")))?;
    let which = Which::Version(version.into());
    let wanted = file.clone();
    let fetched = tokio::task::spawn_blocking(move || release.fetched(&which, vec![wanted])).await??;
    let program = fetched.file(&file).context("the fetcher kept no file asked for")?.to_path_buf();
    tokio::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).await?;
    Ok(program)
}

/// The run's relays, kept in the world so they end with it: stopped when
/// it finishes, once its machines have, and killed when it is dropped
/// unfinished.
#[derive(Default)]
struct RunRelays(Vec<Relay>);

impl Extension for RunRelays {
    fn finish(&mut self) -> BoxFuture<'_, Result<()>> {
        Box::pin(async {
            for relay in self.0.drain(..) {
                relay.0.ended().await;
            }
            Ok(())
        })
    }

    fn kill_now(&mut self) {
        for relay in self.0.drain(..) {
            let Ok(mut running) = relay.0.relay.try_lock() else { continue };
            if let Some(pid) = running.pid() {
                relay.0.tracker.release(pid);
            }
            running.kill();
        }
    }
}

impl Inner {
    /// It stops, if it runs: its machines told, its group released.
    async fn ended(&self) {
        let mut relay = self.relay.lock().await;
        if let Some(pid) = relay.pid() {
            self.tracker.release(pid);
            relay.stop().await;
        }
    }

    /// Its counts now, while it runs.
    async fn counts(&self) -> Option<Counts> {
        let relay = self.relay.lock().await;
        match relay.is_running() {
            true => Some(relay.counts().await),
            false => None,
        }
    }

    /// Everything it has said, in every start.
    async fn logged(&self) -> Vec<String> {
        self.relay.lock().await.logged()
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // Released before the test relay, dropped next, kills it.
        if let Some(pid) = self.relay.get_mut().pid() {
            self.tracker.release(pid);
        }
    }
}

impl Relay {
    /// Which release of the relay program it is, as its `--version` says.
    pub async fn release(&self) -> Result<ReleaseNumber> {
        self.0.relay.lock().await.release()
    }

    /// Its process id while it runs: for the watchdog's test, which kills
    /// a harness and looks for what it left.
    pub async fn pid(&self) -> Option<u32> {
        self.0.relay.lock().await.pid()
    }

    /// It, as `network.relay` and a `y1:` address write it: its address
    /// and its pin.
    pub fn written(&self) -> String {
        format!("{}#{}", self.0.at, self.0.pin)
    }

    /// It, as a machine reaches it across `link`, whose end `end` passes
    /// what reaches it on to the relay: the link's address for it, and
    /// the relay's pin.
    pub fn written_across(&self, link: &Link, end: &str) -> Result<String> {
        link.listens_at(end, self.0.at)?;
        Ok(format!("{}#{}", link.address_of(end)?, self.0.pin))
    }

    /// It handed the place of a machine's connection to it over `times`
    /// times, each to a connection of that machine's from where it is now.
    pub async fn handed_places_over(&self, times: u64) -> Result<()> {
        let checking = async {
            let handed =
                || async { self.0.counts().await.filter(|counts| counts.taken_over >= times).map(drop).ok_or(()) };
            if poll(CHECK_TIMEOUT, handed).await.is_err() {
                bail!("it handed {:?} places over, not {times}", self.0.counts().await.map(|counts| counts.taken_over));
            }
            Ok(())
        };
        let what = format!("hands a machine's place over to its connection from a new network ({times})");
        self.0.steps.record(WHO, what, checking).await
    }

    /// It, written with the pin of another key: what a machine that was
    /// given the wrong relay, or a relay someone stands in for, has.
    pub fn written_with_another_pin(&self) -> String {
        format!("{}#sha256:{}", self.0.at, "5a".repeat(32))
    }

    /// It stops, as a service manager stops it (SIGTERM): it tells every
    /// connection to it, which ends, and nothing answers there.
    pub async fn stops(&self) -> Result<()> {
        let stopping = async {
            let mut relay = self.0.relay.lock().await;
            let pid = relay.pid().context("the relay isn't running")?;
            // Released while it still runs, so its id can't be another's.
            self.0.tracker.release(pid);
            relay.stop().await;
            Ok(())
        };
        self.0.steps.record(WHO, "stops".to_string(), stopping).await
    }

    /// It starts again where it was, with the certificate it had, once
    /// its port is free again.
    pub async fn starts_again(&self) -> Result<()> {
        let starting = async {
            let mut relay = self.0.relay.lock().await;
            relay.try_start_again().await.context("the relay didn't start again")?;
            if let Some(pid) = relay.pid() {
                self.0.tracker.guard(pid)?;
            }
            Ok(())
        };
        self.0.steps.record(WHO, "starts again at the same address".to_string(), starting).await
    }

    /// Exactly `machines` are listened for there (each by its key), and
    /// nobody else.
    pub async fn is_listened_at_by(&self, machines: &[&Machine]) -> Result<()> {
        let names: Vec<&str> = machines.iter().map(|machine| machine.name()).collect();
        let what = match names.as_slice() {
            [] => "is listened at by nobody".to_string(),
            names => format!("is listened at by {}", names.join(" and ")),
        };
        let want = machines.len() as u64;
        let checking = async {
            let listening =
                || async { self.0.counts().await.map(|counts| counts.listening).filter(|n| *n == want).ok_or(()) };
            if poll(CHECK_TIMEOUT, listening).await.is_err() {
                let now = self.0.counts().await.map(|counts| counts.listening);
                bail!("{now:?} keys are listened for at the relay, not {want}");
            }
            Ok(())
        };
        self.0.steps.record(WHO, what, checking).await
    }

    /// Someone else who holds `machine`'s key asks to be listened for
    /// there while `machine` is: refused, so nobody takes a machine's
    /// place at its relay.
    pub async fn refuses_a_second_listener_for(&self, machine: &Machine) -> Result<()> {
        let what = format!("refuses a second listener for {}'s key while {} listens", machine.name(), machine.name());
        let asking = async {
            let at = RelayAt::of(&RelayAddress::parse(&self.written())?);
            let (second, _events) = yori_relay_client::connect(&at, &machine.device_key()?).await?;
            match second.listen().await {
                Err(Failed::Refused(ListenRefused::AlreadyListening)) => Ok(()),
                Err(other) => bail!("the second listener was refused, saying {other}"),
                Ok(()) => bail!("the relay took a second listener for {}'s key", machine.name()),
            }
        };
        self.0.steps.record(WHO, what, asking).await
    }

    /// From now on it lets each key pass `bytes_per_second`, in bursts of
    /// as much: past that it holds packets back, and cuts nothing.
    pub async fn limits_each_key_to(&self, bytes_per_second: u32) -> Result<()> {
        let what = format!("limits each key to {bytes_per_second} bytes a second from now on");
        let limiting = async {
            let text = format!("[key]\nbytes_per_second = {bytes_per_second}\nburst_bytes = {bytes_per_second}\n");
            let limits = self.0.relay.lock().await.limits_file().context("the relay has no limits file")?;
            let fresh = limits.with_extension("new");
            tokio::fs::write(&fresh, text).await?;
            tokio::fs::rename(&fresh, &limits).await?;
            let said = || async {
                let log = self.0.logged().await;
                log.iter().any(|line| line.contains("its limits are in force")).then_some(()).ok_or(())
            };
            if poll(CHECK_TIMEOUT, said).await.is_err() {
                bail!("the relay didn't say it read its limits again; it logged:\n{}", self.logged().await);
            }
            Ok(())
        };
        self.0.steps.record(WHO, what, limiting).await
    }

    /// It held packets back for a key past its limits, and passed them on.
    pub async fn held_packets_back(&self) -> Result<()> {
        let checking = async {
            let held = || async { self.0.counts().await.filter(|counts| counts.held > 0).map(drop).ok_or(()) };
            if poll(CHECK_TIMEOUT, held).await.is_err() {
                bail!("the relay held nothing back: {:?}", self.0.counts().await);
            }
            Ok(())
        };
        self.0.steps.record(WHO, "held packets back for a key past its limits".to_string(), checking).await
    }

    /// It passed packets between machines, and its log, which says how
    /// many, holds no key, fingerprint or address of `machines`.
    pub async fn logged_counts_and_nothing_of(&self, machines: &[&Machine]) -> Result<()> {
        let names: Vec<&str> = machines.iter().map(|machine| machine.name()).collect();
        let what = format!("logged how much it passed, and no key or address of {}", names.join(" or "));
        let checking = async {
            let passed = || async {
                let log = self.0.logged().await;
                log.iter().any(|line| line.contains("packets") && !line.contains(" 0 packets")).then_some(()).ok_or(())
            };
            if poll(CHECK_TIMEOUT, passed).await.is_err() {
                bail!("the relay's log says nothing passed:\n{}", self.logged().await);
            }
            // The line it listens with names its address by design.
            let said = self.0.logged().await;
            let log =
                said.iter().filter(|line| !line.starts_with(LISTENING_LINE)).cloned().collect::<Vec<_>>().join("\n");
            for machine in machines {
                let key = machine.device_key()?.public();
                let fingerprint = key.fingerprint();
                let named = [key.to_string(), fingerprint.to_string(), fingerprint.hex(), fingerprint.short()];
                if let Some(found) = named.iter().find(|text| log.contains(text.as_str())) {
                    bail!("the relay's log holds {found} of {}:\n{log}", machine.name());
                }
            }
            if log.contains("127.0.0.1") {
                bail!("the relay's log holds an address:\n{log}");
            }
            Ok(())
        };
        self.0.steps.record(WHO, what, checking).await
    }

    async fn logged(&self) -> String {
        self.0.logged().await.join("\n")
    }
}
