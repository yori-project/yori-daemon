//! Tests only: the relay program, `yori-relay`, started for a test.
//! The daemon side's tests reach a relay as its machines do, a program of
//! another repository, through what the relay's README calls its interface
//! for tests: the settings for tests, the listening line, the counts socket
//! and the stop. Nothing of the relay's library is used, and no daemon
//! crate, so `yori-net`'s tests use it without a cycle.
//!
//! The relay is the program `YORI_RELAY_BIN` names, or the one the daemon
//! end's runner fetched for its runs with the variable unset. It runs on loopback in
//! a process group of its own, with a certificate made for the test, and
//! lives on no runtime: its log is read on a `std` thread and its counts
//! asked on a `std` socket, so a test that drops a runtime mid-test still
//! reads both. The async forms run the same code off the test's runtime; a
//! test with no runtime calls the `_blocking` ones.

mod blocked;
pub mod certificates;
pub mod counts;
pub mod release;
mod running;
mod scratch;
pub mod waiting;

use anyhow::{Context as _, Result, anyhow};
use certificates::{Certificates, Shown};
use counts::Counts;
use running::{NotStarted, Running, STARTED_VAR};
use scratch::Scratch;
use std::io::Read as _;
use std::net::SocketAddr;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use waiting::{POLL, WAIT};
use yori_relay_protocol::pin::Pin;

/// The variable that names the relay program a test runs. Every recipe
/// that runs tests sets it, through `scripts/with-test-yori.sh`.
pub const RELAY_BIN_VAR: &str = "YORI_RELAY_BIN";

/// How a test relay is started.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Where it listens: for UDP, and for TCP unless `tcp_at` says. A port
    /// on 127.0.0.1 the OS picks, when left out.
    pub listen: Option<SocketAddr>,
    /// Where TCP listens instead.
    pub tcp_at: Option<SocketAddr>,
    /// Its limits file's text.
    pub limits: Option<String>,
    /// Timers set for the test; the rest keep the relay's own.
    pub timers: Vec<(Timer, Duration)>,
    /// What it shows, in place of the test's own certificate.
    pub shown: Option<Shown>,
    /// The relay program to run, in place of the one every test runs
    /// ([`program`]): a release's, for a test that needs that release.
    pub program: Option<PathBuf>,
}

/// A relay's timers a test may set (the relay's README, "Its interface for
/// tests").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timer {
    ProvedWithin,
    AcceptedWithin,
    SilentFor,
    PlaceGrace,
    RefusedWithin,
    RereadEvery,
    CountEvery,
}

impl Timer {
    /// Its name, as the relay takes it.
    fn name(self) -> &'static str {
        match self {
            Timer::ProvedWithin => "proved_within",
            Timer::AcceptedWithin => "accepted_within",
            Timer::SilentFor => "silent_for",
            Timer::PlaceGrace => "place_grace",
            Timer::RefusedWithin => "refused_within",
            Timer::RereadEvery => "reread_every",
            Timer::CountEvery => "count_every",
        }
    }
}

/// A relay program a test started, on loopback. Dropping it kills it.
pub struct TestRelay {
    running: Option<Running>,
    plan: Plan,
    /// The authority its certificate is under, for a machine that checks
    /// it by name.
    pub certificates: Certificates,
    /// Where it is, kept while it is stopped for a start again.
    udp: SocketAddr,
    tcp: SocketAddr,
    pin: Pin,
    /// Its counts socket's folder, a fresh one each start.
    counts: PathBuf,
    /// What it said in its starts before this one.
    said_before: Vec<String>,
    /// Which start this is ([`TestRelay::start_number`]).
    starts: u32,
}

impl TestRelay {
    /// A relay as [`Options::default`] says.
    pub async fn start() -> TestRelay {
        TestRelay::with(Options::default()).await
    }

    /// A relay as `options` say: tried again until [`WAIT`] while its port
    /// is taken.
    pub async fn with(options: Options) -> TestRelay {
        tokio::task::spawn_blocking(move || TestRelay::with_blocking(options)).await.unwrap()
    }

    /// [`TestRelay::start`], for a test with no runtime.
    pub fn start_blocking() -> TestRelay {
        TestRelay::with_blocking(Options::default())
    }

    /// [`TestRelay::with`], for a test with no runtime.
    pub fn with_blocking(options: Options) -> TestRelay {
        TestRelay::started(options).unwrap_or_else(|e| panic!("{e:#}"))
    }

    /// A relay as `options` say, started once: refused, rather than tried
    /// again, if a port it is given is taken, for a test that then picks
    /// others.
    pub async fn try_with(options: Options) -> Result<TestRelay> {
        tokio::task::spawn_blocking(move || TestRelay::started_once(options)).await.unwrap()
    }

    /// Which release it is, as its `--version` says.
    pub fn release(&self) -> Result<release::ReleaseNumber> {
        release::release_of(&self.plan.program)
    }

    /// Where it listens for QUIC.
    pub fn udp_addr(&self) -> SocketAddr {
        self.udp
    }

    /// Where it listens for TLS over TCP.
    pub fn tcp_addr(&self) -> SocketAddr {
        self.tcp
    }

    /// The pin of what it shows.
    pub fn pin(&self) -> Pin {
        self.pin
    }

    /// Which start of it this is: 1 for the first, one more for each
    /// start again. Its counts are totals since this start.
    pub fn start_number(&self) -> u32 {
        self.starts
    }

    /// Whether it runs: not between a stop and a start again.
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Its process id while it runs: its process group's too.
    pub fn pid(&self) -> Option<u32> {
        self.running.as_ref().map(Running::pid)
    }

    /// Its limits file, when it was started with one: rewritten in one
    /// step (a rename), it is read again within `reread_every`.
    pub fn limits_file(&self) -> Option<PathBuf> {
        self.plan.options.limits.is_some().then(|| self.plan.scratch.limits())
    }

    /// What it has said so far, in every start.
    pub fn logged(&self) -> Vec<String> {
        let now = self.running.as_ref().map(Running::logged).unwrap_or_default();
        [self.said_before.clone(), now].concat()
    }

    /// Its counts, taken as it is asked.
    pub async fn counts(&self) -> Counts {
        let folder = self.counts.clone();
        tokio::task::spawn_blocking(move || counts_in(&folder)).await.unwrap()
    }

    /// [`TestRelay::counts`], from a synchronous closure or a test with no
    /// runtime.
    pub fn counts_blocking(&self) -> Counts {
        counts_in(&self.counts)
    }

    /// Stop it with SIGTERM, as a service manager would, and wait for it
    /// to exit: it tells every machine first.
    pub async fn stop(&mut self) {
        let running = self.running.take().expect("a relay that runs");
        let said = tokio::task::spawn_blocking(move || running.stop()).await.unwrap();
        self.said_before.extend(said.unwrap_or_else(|e| panic!("{e:#}")));
    }

    /// Stop it at once with SIGKILL, telling no machine, as a crash or a
    /// harness dropped unfinished does. What it said is kept.
    pub fn kill(&mut self) {
        if let Some(running) = self.running.take() {
            self.said_before.extend(running.logged());
        }
    }

    /// [`TestRelay::stop`], for a test with no runtime.
    pub fn stop_blocking(&mut self) {
        let running = self.running.take().expect("a relay that runs");
        self.said_before.extend(running.stop().unwrap_or_else(|e| panic!("{e:#}")));
    }

    /// Start it again, stopped, at the same addresses and showing the
    /// same certificate, once they are free: as a relay restarted.
    pub async fn start_again(&mut self) {
        self.try_start_again().await.unwrap_or_else(|e| panic!("{e:#}"));
    }

    /// [`TestRelay::start_again`], or why it didn't start within [`WAIT`]:
    /// for a caller that reports failures rather than panics (a scenario).
    pub async fn try_start_again(&mut self) -> Result<()> {
        anyhow::ensure!(self.running.is_none(), "the relay is running");
        let tcp_at = (self.tcp != self.udp).then_some(self.tcp);
        let plan = Plan {
            options: Options { listen: Some(self.udp), tcp_at, ..self.plan.options.clone() },
            ..self.plan.clone()
        };
        let (running, counts) = tokio::task::spawn_blocking(move || plan.start_until_free()).await??;
        (self.running, self.counts) = (Some(running), counts);
        self.starts += 1;
        Ok(())
    }

    /// A relay as `options` say, started again while its port is taken.
    fn started(options: Options) -> Result<TestRelay> {
        let (plan, certificates) = Plan::new(options)?;
        let (running, counts) = plan.start_until_free()?;
        Ok(TestRelay::of(plan, certificates, running, counts))
    }

    /// A relay as `options` say, started once.
    pub(crate) fn started_once(options: Options) -> Result<TestRelay> {
        let (plan, certificates) = Plan::new(options)?;
        let counts = plan.scratch.counts_folder();
        match Running::start(plan.command(&counts)) {
            Ok(running) => Ok(TestRelay::of(plan, certificates, running, counts)),
            Err(NotStarted::PortTaken(said)) => Err(anyhow!("its port was taken: {said}")),
            Err(NotStarted::Failed(e)) => Err(e),
        }
    }

    fn of(plan: Plan, certificates: Certificates, running: Running, counts: PathBuf) -> TestRelay {
        let (udp, tcp, pin) = (running.udp, running.tcp, running.pin);
        TestRelay {
            running: Some(running),
            plan,
            certificates,
            udp,
            tcp,
            pin,
            counts,
            said_before: Vec::new(),
            starts: 1,
        }
    }
}

/// How a test's relay is started: the program, its scratch folder with its
/// certificate and limits files, and the options.
#[derive(Clone)]
struct Plan {
    program: PathBuf,
    scratch: Scratch,
    options: Options,
}

impl Plan {
    /// The plan for `options`: its files written in a scratch folder of its
    /// own, and the certificates made for the test.
    fn new(options: Options) -> Result<(Plan, Certificates)> {
        let program = match &options.program {
            Some(program) => program.clone(),
            None => program()?,
        };
        let scratch = Scratch::new()?;
        let certificates = Certificates::new();
        let shown = options.shown.as_ref().unwrap_or(&certificates.shown);
        std::fs::write(scratch.certificate(), &shown.certificate)?;
        std::fs::write(scratch.key(), &shown.key)?;
        if let Some(limits) = &options.limits {
            std::fs::write(scratch.limits(), limits)?;
        }
        Ok((Plan { program, scratch, options }, certificates))
    }

    /// Start the relay, again with a fresh counts folder while its port is
    /// taken, until [`WAIT`]: it and its counts folder.
    fn start_until_free(&self) -> Result<(Running, PathBuf)> {
        let deadline = Instant::now() + WAIT;
        loop {
            let counts = self.scratch.counts_folder();
            match Running::start(self.command(&counts)) {
                Ok(running) => return Ok((running, counts)),
                Err(NotStarted::PortTaken(said)) if Instant::now() >= deadline => {
                    return Err(anyhow!("its port was never free within {} s: {said}", WAIT.as_secs()));
                }
                Err(NotStarted::PortTaken(_)) => std::thread::sleep(POLL * 2),
                Err(NotStarted::Failed(e)) => return Err(e),
            }
        }
    }

    /// The relay as a test starts it: nothing of the test's environment but
    /// the marker (this process, its parent) and the settings asked for.
    fn command(&self, counts: &Path) -> Command {
        let options = &self.options;
        let mut command = Command::new(&self.program);
        command.env_clear().env(STARTED_VAR, std::process::id().to_string());
        command.env("YORI_RELAY_TEST_COUNTS", counts);
        if !options.timers.is_empty() {
            let timers: Vec<String> =
                options.timers.iter().map(|(timer, to)| format!("{}={}ms", timer.name(), to.as_millis())).collect();
            command.env("YORI_RELAY_TEST_TIMERS", timers.join(" "));
        }
        if let Some(tcp_at) = options.tcp_at {
            command.env("YORI_RELAY_TEST_TCP_AT", tcp_at.to_string());
        }
        command.arg("--listen").arg(options.listen.unwrap_or_else(anywhere).to_string());
        command.arg("--certificate").arg(self.scratch.certificate()).arg("--key").arg(self.scratch.key());
        if options.limits.is_some() {
            command.arg("--limits").arg(self.scratch.limits());
        }
        command
    }
}

/// The relay a runner had for its runs ([`use_program`]), which beats
/// `YORI_RELAY_BIN`.
static USED: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Run this relay program from now on in this process, as a runner had it
/// for its runs (fetched from a release when `YORI_RELAY_BIN` is unset).
/// The first call wins; call it before any relay starts.
pub fn use_program(relay: PathBuf) {
    let _ = USED.set(relay);
}

/// The relay program a test runs: the one a runner had ([`use_program`]),
/// else the one `YORI_RELAY_BIN` names.
pub fn program() -> Result<PathBuf> {
    if let Some(relay) = USED.get() {
        return Ok(relay.clone());
    }
    let named = std::env::var_os(RELAY_BIN_VAR).with_context(|| {
        format!(
            "{RELAY_BIN_VAR} isn't set: it names the relay program a test runs. Every recipe that runs tests sets \
             it (`just check`, `just quick`, `just test`, `just slow-tests`, `just root-tests`), \
             through scripts/with-test-yori.sh"
        )
    })?;
    Ok(PathBuf::from(named))
}

/// The counts the relay answers on its counts socket in `folder`.
fn counts_in(folder: &Path) -> Counts {
    let socket = folder.join("counts.sock");
    let mut answer = String::new();
    let asked = UnixStream::connect(&socket).and_then(|mut asking| asking.read_to_string(&mut answer));
    asked.unwrap_or_else(|e| panic!("asking {} for the relay's counts: {e}", socket.display()));
    Counts::parse(&answer).unwrap_or_else(|e| panic!("the relay's counts: {e:#}"))
}

/// A port on 127.0.0.1 the OS picks.
pub(crate) fn anywhere() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 0))
}
