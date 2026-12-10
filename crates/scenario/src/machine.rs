//! Machines: isolated daemons, each with its own `YORI_HOME` inside the
//! run's scratch root.
//!
//! **Process** mode runs the real `yori daemon` binary; people reach it
//! through its Unix socket, which grants Owner (as for anyone on that
//! machine). Any other kind is an end's, added to the core as a running
//! daemon it drives through [`runtime::DaemonRuntime`]:
//! it says how that daemon starts, stops and admits a person, and so may
//! connect protocol people over in-memory streams with exactly the role a
//! scenario gives them, which the shipped binary has no way to claim. Such
//! a daemon runs inside the harness; its holders run there too, or as
//! processes ([`runtime::AddedHolders`]).
//!
//! A process machine's daemon can be restarted onto a new build
//! ([`Machine::restarts_onto_a_new_build`], what `just install` does) or
//! crash ([`Machine::daemon_crashes`]) and start again
//! ([`Machine::daemon_starts_again`]), or be stopped by its person
//! ([`Machine::daemon_stopped_cleanly`]). Its programs run in holders, which
//! outlive daemons; the machine stops those too when the run ends.

mod without;

mod builder;
pub(crate) mod builds;
mod clients;
mod files;
mod network;
mod private_state;
mod reachable;
mod restarts;
pub(crate) mod runtime;
mod settings;
mod stand_in_app;
pub(crate) mod starting;
mod stopped;
mod stopping;
mod taking_on;
mod trust;
mod updates;
mod yori_command;

pub(crate) use builds::{Preparing, salted_again, time_preparing, write_executable};
pub use reachable::a_client_on_loopback;
pub(crate) use settings::{NEVER_CHECKS, Settings, path_for};
use settings::{RELEASES_VAR, from_the_run};
use starting::StartedBy;
pub use yori_command::Said;

use crate::World;
use crate::build_placing::PlacesBuilds;
use crate::daemon_checks::DaemonChecks;
use crate::holders;
use crate::net::Endpoint;
use crate::slice::MachineSlice;
use crate::transcript::{MachineRecord, Steps};
use crate::watchdog::Watchdog;
use anyhow::{Context as _, Result};
use runtime::{AddedHolders, AddedKind, DaemonRuntime};
use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::process::Child;
use tokio::task::JoinHandle;

/// How a machine's daemon runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The real `yori daemon` binary.
    Process,
    /// A kind an end adds, inside the harness, by what that kind is called
    /// ([`DaemonRuntime::kind_name`]).
    Added(&'static str),
}

/// A machine in the world. Cheap to clone; the world stops it at the end.
#[derive(Clone)]
pub struct Machine(pub(crate) Arc<Inner>);

pub(crate) struct Inner {
    pub name: String,
    pub home: PathBuf,
    steps: Arc<Steps>,
    kind: Kind,
    /// Where its daemon listens for other machines, once it does: the
    /// run's links pass what reaches this machine on to it (`crate::net`).
    endpoint: Endpoint,
    /// The run's LAN, which every daemon it starts is given.
    lan: Option<SocketAddr>,
    /// Where every `yori` it starts fetches releases from: the run's
    /// release host.
    releases: Option<String>,
    /// What its end checks of its daemon's own files, if its end knows them.
    checks: Option<Arc<dyn DaemonChecks>>,
}

/// What a machine shares with its run: the story's steps, the watchdog
/// that guards its processes, and its end's checks of a daemon's files.
pub(crate) struct FromTheRun {
    pub steps: Arc<Steps>,
    pub watchdog: Option<Arc<Watchdog>>,
    pub checks: Option<Arc<dyn DaemonChecks>>,
    /// How its end places its build in its home, if it does.
    pub builds: Option<Arc<dyn PlacesBuilds>>,
}

enum Kind {
    Process(Box<Process>),
    /// A kind its end adds: the daemon's end's in-process daemon.
    Added(Box<dyn DaemonRuntime>),
}

struct Process {
    watchdog: Arc<Watchdog>,
    /// `None` between a crash and the next start.
    running: Mutex<Option<Running>>,
    /// The binary the daemon runs, and the next start runs: a restart
    /// moves it to the new build.
    binary: Mutex<Binary>,
    /// New builds made so far.
    builds: AtomicU32,
    /// Where new builds (copies of `yori`, about 100 MB in a debug build)
    /// and the scratch install dir go: on disk under the target dir, not
    /// in `/tmp` (often a small RAM disk). Deleted when the machine stops.
    builds_dir: PathBuf,
    /// The machine's own capped slice its daemon and holders run in, when
    /// there is a systemd user manager (crate::slice).
    slice: Option<MachineSlice>,
    /// Who starts its daemon, the first time and every time after.
    started_by: StartedBy,
}

/// A `yori` binary, and when it was last modified: shown in `story.md`
/// so a run on an old build is visible.
#[derive(Clone)]
struct Binary {
    path: PathBuf,
    modified: Option<std::time::SystemTime>,
}

impl Binary {
    async fn at(path: PathBuf) -> Binary {
        let modified = tokio::fs::metadata(&path).await.ok().and_then(|m| m.modified().ok());
        Binary { path, modified }
    }
}

/// A `yori daemon` process this harness started (directly, or through
/// `yori restart`), and the tasks copying its output to `daemon.log`.
struct Running {
    pid: u32,
    /// `None` for a daemon `yori restart` started: it isn't our child.
    child: Option<Child>,
    /// For a daemon that isn't our child: its command line when the
    /// harness took it on. It is signalled only while that is still its
    /// command line, so a pid reused after it exited is never touched.
    cmdline: Option<String>,
    logging: Vec<JoinHandle<()>>,
}

impl Running {
    /// Still the daemon this harness started (a child not yet reaped is).
    fn is_ours(&self) -> bool {
        match &self.cmdline {
            None => true,
            Some(line) => holders::runs(self.pid, line),
        }
    }

    /// Still running. Our child is checked without reaping it (`WNOWAIT`):
    /// until `stop` reaps it, its pid (and so its process group) stays
    /// ours, which is what makes `stop`'s kill of that group safe.
    fn is_up(&self) -> bool {
        match &self.child {
            Some(_) => !has_exited(self.pid),
            None => self.is_ours(),
        }
    }
}

/// `w.machine("studio")`: awaiting it starts a process machine;
/// `.in_process()` starts an in-process one instead.
pub struct MachineBuilder<'w> {
    world: &'w mut World,
    name: String,
    /// A kind its end adds, in place of a process machine.
    added: Option<AddedKind>,
    idle_timeout: Option<Duration>,
    without: Vec<String>,
    /// The `yori` its daemon runs, if not this build's: a release's.
    binary: Option<PathBuf>,
    started_by: StartedBy,
}

/// How long a daemon may take to say it listens, once started: far longer
/// than a check's [`CHECK_TIMEOUT`], since a daemon reads its whole binary
/// to tell which build it is before it listens, and a run starts many at
/// once on a machine that may be loaded by builds and other tests.
pub(crate) const DAEMON_START_TIMEOUT: Duration = Duration::from_secs(60);

/// How long `yori restart` may take, and the old daemon to exit once it
/// has handed over: far longer than a check's [`CHECK_TIMEOUT`], since a
/// restart copies, hashes and syncs to disk whole builds (three of about
/// 100 MB each in a debug build), which a busy machine takes well over
/// 10 s to do. Ordinary checks keep theirs.
pub(crate) const RESTART_TIMEOUT: Duration = Duration::from_secs(60);

/// What every daemon of the harness, and every program it starts, runs
/// with besides: git never reads the host's settings.
pub(crate) const GIT_ISOLATION: [(&str, &str); 2] =
    [("GIT_CONFIG_GLOBAL", "/dev/null"), ("GIT_CONFIG_SYSTEM", "/dev/null")];

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 16
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
}

impl Machine {
    /// What its end checks of its daemon's own files, if its end knows them.
    pub(crate) fn daemon_checks(&self) -> Option<Arc<dyn DaemonChecks>> {
        self.0.checks.clone()
    }
}

impl Machine {
    /// Its name, as people and the story call it.
    pub fn name(&self) -> &str {
        &self.0.name
    }

    /// The steps of its run, which the story tells: an end records its
    /// steps of this machine in them, by its name.
    pub fn steps(&self) -> &Arc<Steps> {
        &self.0.steps
    }

    /// Record a check of this machine that was made at once.
    pub(crate) fn record_now<T>(&self, what: String, result: Result<T>) -> Result<T> {
        self.0.steps.record_now(&self.0.name, what, result)
    }

    /// Run a step of this machine that takes time, and record it with how
    /// long it took.
    pub(crate) async fn record_step<T>(&self, what: String, step: impl Future<Output = Result<T>>) -> Result<T> {
        self.0.steps.record(&self.0.name, what, step).await
    }

    /// Whether it runs the real daemon binary or a daemon of a kind an end
    /// adds.
    pub fn mode(&self) -> Mode {
        match &self.0.kind {
            Kind::Process(..) => Mode::Process,
            Kind::Added(added) => Mode::Added(added.kind_name()),
        }
    }

    /// This machine's `YORI_HOME`.
    pub fn home(&self) -> &Path {
        &self.0.home
    }

    /// The folder a person starts the session `name` in (made if need be):
    /// sessions are named after their folder, so the story's name for a
    /// terminal is its session's (`demo`, its terminal `demo/1`).
    pub(crate) fn folder(&self, name: &str) -> Result<PathBuf> {
        let dir = self.0.home.join("folders").join(name);
        std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
        Ok(dir)
    }

    /// The daemon's process id, in process mode, while one runs.
    pub fn pid(&self) -> Option<u32> {
        match &self.0.kind {
            Kind::Process(p) => p.running.lock().unwrap().as_ref().map(|r| r.pid),
            Kind::Added(..) => None,
        }
    }

    /// The pids of this machine's holders (process mode, or in-process
    /// with a process cap).
    pub fn holder_pids(&self) -> Vec<u32> {
        match self.holders_are_processes() {
            true => holders::running(&self.0.home),
            false => Vec::new(),
        }
    }

    /// Whether its terminals get cgroups of their own: its holders are
    /// processes in its own slice of a systemd user manager (Linux). A
    /// machine without one gets the per-user fallback.
    pub fn has_cgroups(&self) -> bool {
        match &self.0.kind {
            Kind::Process(p) => p.slice.is_some(),
            Kind::Added(added) => added.holders() == AddedHolders::Processes { cgroups: true },
        }
    }

    /// Whether its holders are processes of their own: a process machine's
    /// are, and an added kind's may be.
    pub(crate) fn holders_are_processes(&self) -> bool {
        match &self.0.kind {
            Kind::Process(_) => true,
            Kind::Added(added) => added.holders() != AddedHolders::InProcess,
        }
    }

    /// Its daemon of an added kind, as its end's type `T`: for that end's
    /// own readers of it.
    pub fn added<T: DaemonRuntime>(&self) -> Option<&T> {
        match &self.0.kind {
            Kind::Added(added) => {
                let added: &dyn std::any::Any = added.as_ref();
                added.downcast_ref::<T>()
            }
            Kind::Process(_) => None,
        }
    }

    fn socket(&self) -> PathBuf {
        self.0.home.join("daemon.sock")
    }

    /// Whether its daemon is still up: a CLI person only runs `yori` while
    /// it is, because `yori` starts a daemon of its own when none answers.
    pub fn is_up(&self) -> bool {
        match &self.0.kind {
            Kind::Process(p) => p.running.lock().unwrap().as_ref().is_some_and(Running::is_up),
            Kind::Added(added) => added.is_up(),
        }
    }

    pub(crate) fn record(&self) -> MachineRecord {
        MachineRecord {
            name: self.0.name.clone(),
            mode: self.mode(),
            home: self.0.home.clone(),
            log: Some(self.0.home.join("daemon.log")),
            pid: self.pid(),
            binary: self.binary().map(|b| b.path),
            binary_modified: self.binary().and_then(|b| b.modified),
        }
    }

    fn binary(&self) -> Option<Binary> {
        match &self.0.kind {
            Kind::Process(p) => Some(p.binary.lock().unwrap().clone()),
            Kind::Added(..) => None,
        }
    }
}

/// Whether our child `pid` has exited, without reaping it (`WNOWAIT`), so
/// its id can't be reused until we reap it ourselves.
pub fn has_exited(pid: u32) -> bool {
    let id: libc::id_t = pid;
    // SAFETY: `info` is a valid, writable, zeroed siginfo_t for the call.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: as above; WNOHANG makes this return at once.
    let r = unsafe { libc::waitid(libc::P_PID, id, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) };
    // Linux's libc reads `si_pid` through a method, macOS's as a field.
    #[cfg(target_os = "linux")]
    // SAFETY: waitid filled `info` (or left it zeroed: no child has exited).
    let exited = unsafe { info.si_pid() };
    #[cfg(not(target_os = "linux"))]
    let exited = info.si_pid;
    r != 0 || exited != 0
}

impl Machine {
    /// Where every `yori` this machine's people start fetches releases from,
    /// as the variable that says it: the run's release host
    /// (`crate::RunReleaseHost`), so nothing of the run reaches the real
    /// releases' host. An end that starts a process of its own for this
    /// machine (the app) gives it this too.
    pub fn releases_env(&self) -> Option<(&'static str, String)> {
        self.0.releases.clone().map(|at| (RELEASES_VAR, at))
    }

    /// What the run gives every daemon this machine starts: its LAN and its
    /// release host.
    fn given_by_the_run(&self) -> Vec<(&'static str, String)> {
        from_the_run(self.0.lan, self.0.releases.as_deref())
    }
}

#[cfg(test)]
mod tests;
