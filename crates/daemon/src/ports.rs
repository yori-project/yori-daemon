//! The TCP ports a terminal's programs listen on, told to the machine's
//! Owners in its listing (`TerminalInfo::ports`, `Change::Ports`), and
//! every port the user's programs listen on, looked up when an Owner asks
//! (`Ports`).
//!
//! **Whose.** A terminal's processes are those in its cgroup, where it has
//! one, else its program and every process descended from it; at most
//! [`processes::MAX_TERMINAL_PROCESSES`], past which a lookup fails
//! ([`processes`]).
//!
//! **When.** Never on a timer: an idle machine looks nothing up. A
//! terminal is looked at [`PORTS_AFTER`] after its program starts or
//! writes output (a server says it is ready as it starts listening), at
//! once as the daemon takes a running one over and when a process holding
//! one of its ports ends; at most once per [`PORTS_AFTER`] each ([`due`]).
//! Every lookup is counted (`Lookups::count`, read by tests), so a test
//! proves an idle machine makes none. A lookup that fails tells nothing:
//! what was told stands, and the next one tries again.
//!
//! **How.** What the system says is read at the edge, one module per
//! system with the same functions: `os_linux` (the kernel's socket
//! diagnostics, matched to the socket inodes in `/proc/<pid>/fd`) and
//! `os_macos` (libproc). Matching and what is told are pure
//! ([`listening`]).
//!
//! [`PORTS_AFTER`]: yori_proto::timers::Timers::ports_look_after

mod daemon;
mod due;
mod exits;
#[cfg(target_os = "linux")]
mod inodes;
mod listening;
mod processes;
mod watch;

#[cfg(target_os = "linux")]
#[path = "ports/os_linux.rs"]
mod os;
#[cfg(target_os = "macos")]
#[path = "ports/os_macos.rs"]
mod os;
#[cfg(target_os = "linux")]
mod sock_diag;
#[cfg(any(target_os = "macos", test))]
mod socket_info;

use crate::holder::sweep;
use crate::log::{Log, log};
pub(crate) use daemon::Taken;
pub(crate) use due::Why;
use listening::Held;
pub(crate) use processes::Processes;
use std::io;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
pub(crate) use watch::Watch;
use yori_proto::Port;

/// How long a failure said in the log isn't said again: a different one
/// is said at once.
const SAY_AGAIN_AFTER: Duration = Duration::from_secs(60);

/// How a terminal's ports are found: on the system, or as a test says.
type Find = Box<dyn Fn(&Processes) -> io::Result<Vec<Held>> + Send + Sync>;

/// The daemon's port lookups: counted, and their failures logged.
pub(crate) struct Lookups {
    count: AtomicU64,
    find: Find,
    said: Mutex<Option<Said>>,
    log: Log,
}

/// The last failure said in the log, and when.
struct Said {
    why: String,
    at: Instant,
}

impl Lookups {
    pub(crate) fn new(log: Log) -> Lookups {
        Lookups::finding(log, Box::new(on_the_system))
    }

    /// Lookups that find a terminal's ports with `find`.
    fn finding(log: Log, find: Find) -> Lookups {
        Lookups { count: AtomicU64::new(0), find, said: Mutex::new(None), log }
    }

    /// How many lookups have run, of a terminal's ports or the user's.
    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) fn count(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }

    /// The ports a terminal's `processes` listen on, each with a process
    /// holding it. Blocks on the system: call it off the async threads.
    fn of_terminal(&self, processes: &Processes) -> io::Result<Vec<Held>> {
        self.count.fetch_add(1, Ordering::Relaxed);
        (self.find)(processes)
    }

    /// Every port this user's processes listen on. Blocks on the system:
    /// call it off the async threads.
    pub(crate) fn of_user(&self) -> io::Result<Vec<Port>> {
        self.count.fetch_add(1, Ordering::Relaxed);
        let mut held = os::held(&sweep::of_this_user())?;
        attach_programs(&mut held);
        Ok(listening::told(&held))
    }

    /// Ports couldn't be looked up, or watched, as they should: said in the
    /// log, unless the same was said within [`SAY_AGAIN_AFTER`].
    fn said(&self, e: &io::Error) {
        let (why, now) = (e.to_string(), Instant::now());
        let mut said = self.said.lock().unwrap();
        if says_again(said.as_ref(), &why, now) {
            log!(self.log, "yori: a terminal's ports couldn't be looked up or watched, so what was told stands: {why}");
            *said = Some(Said { why, at: now });
        }
    }
}

/// A terminal's ports as the system says them, with each listening
/// process's short program name attached.
fn on_the_system(processes: &Processes) -> io::Result<Vec<Held>> {
    let mut held = os::held(&processes.pids()?)?;
    attach_programs(&mut held);
    Ok(held)
}

/// Fill in `port.program` for each listening socket, reading each distinct
/// PID's [`yori_proto::Program`] at most once per lookup.
fn attach_programs(held: &mut [Held]) {
    if held.is_empty() {
        return;
    }
    let mut programs: std::collections::BTreeMap<u32, Option<yori_proto::Program>> = std::collections::BTreeMap::new();
    for h in held {
        h.port.program = programs.entry(h.pid).or_insert_with(|| crate::holder::program::of_pid(h.pid)).clone();
    }
}

/// Whether failure `why`, at `now`, is said, `last` being the last one said.
fn says_again(last: Option<&Said>, why: &str, now: Instant) -> bool {
    last.is_none_or(|l| l.why != why || now.duration_since(l.at) >= SAY_AGAIN_AFTER)
}

#[cfg(test)]
mod tests;
