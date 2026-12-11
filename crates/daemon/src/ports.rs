//! The TCP ports a terminal's programs listen on, told to the machine's
//! Owners in its listing (`TerminalInfo::ports`, `Change::Ports`), and
//! every port the user's programs listen on, looked up when an Owner asks
//! (`Ports`).
//!
//! **Whose.** A terminal's processes are those in its cgroup, where it has
//! one, else those carrying its token or in its program's Unix session
//! (as [`sweep`] finds them). A terminal has at most
//! [`MAX_TERMINAL_PROCESSES`] (sessions.md, "Limits"), and no more are
//! looked at.
//!
//! **When.** Never on a timer: an idle machine looks nothing up. A
//! terminal is looked at once as the daemon takes it over, [`PORTS_AFTER`]
//! after its program writes output (a server says it is ready as it
//! starts listening), and at once when a process holding one of its ports
//! ends; at most once per [`PORTS_AFTER`] each ([`due`]). Every lookup is
//! counted (`Lookups::count`, read by tests), so a test proves an idle
//! machine makes none.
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

use crate::holder::sweep::{self, Session};
use crate::log::{Log, log};
use listening::Held;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
pub(crate) use watch::Watch;
use yori_proto::Port;

/// The most processes of one terminal looked at: as many as its cgroup
/// may hold.
pub(crate) const MAX_TERMINAL_PROCESSES: usize = 4096;

/// Which processes are a terminal's.
#[derive(Debug, Clone)]
pub(crate) enum Processes {
    /// Those in its cgroup, this directory.
    Cgroup(PathBuf),
    /// Those carrying its token, or in its program's Unix session.
    Marked { token: String, session: Option<Session> },
}

/// The daemon's port lookups: counted, and the first that fails logged.
pub(crate) struct Lookups {
    count: AtomicU64,
    failed: AtomicBool,
    log: Log,
}

impl Lookups {
    pub(crate) fn new(log: Log) -> Lookups {
        Lookups { count: AtomicU64::new(0), failed: AtomicBool::new(false), log }
    }

    /// How many lookups have run, of a terminal's ports or the user's.
    #[cfg(feature = "test-hooks")]
    pub(crate) fn count(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }

    /// The ports a terminal's `processes` listen on, each with a process
    /// holding it. Blocks on the system: call it off the async threads.
    /// What can't be read is logged once and told as no ports.
    fn of_terminal(&self, processes: &Processes) -> Vec<Held> {
        self.count.fetch_add(1, Ordering::Relaxed);
        let held = match processes {
            Processes::Cgroup(dir) => cgroup_processes(dir).and_then(|pids| os::held(&pids)),
            Processes::Marked { token, session } => os::held(&sweep::of_this_user()).map(|held| {
                let pids: Vec<u32> = held.iter().map(|h| h.pid).collect();
                let marked = sweep::marked_among(Some(token), *session, &pids);
                held.into_iter().filter(|h| marked.contains(&h.pid)).collect()
            }),
        };
        self.or_said(held)
    }

    /// Every port this user's processes listen on. Blocks on the system:
    /// call it off the async threads.
    pub(crate) fn of_user(&self) -> std::io::Result<Vec<Port>> {
        self.count.fetch_add(1, Ordering::Relaxed);
        Ok(listening::told(&os::held(&sweep::of_this_user())?))
    }

    fn or_said(&self, held: std::io::Result<Vec<Held>>) -> Vec<Held> {
        held.unwrap_or_else(|e| {
            self.said(&e);
            Vec::new()
        })
    }

    /// Ports can't be looked up, or watched, as they should: logged the
    /// first time only, as it would be again on every lookup.
    fn said(&self, e: &std::io::Error) {
        if !self.failed.swap(true, Ordering::Relaxed) {
            log!(self.log, "yori: terminals' ports can't be looked up or watched, so they may be told wrong: {e}");
        }
    }
}

/// The processes in the cgroup `dir`, at most [`MAX_TERMINAL_PROCESSES`];
/// none once it is removed (its terminal's program has ended).
fn cgroup_processes(dir: &std::path::Path) -> std::io::Result<Vec<u32>> {
    let procs = match std::fs::read_to_string(dir.join("cgroup.procs")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        read => read?,
    };
    Ok(procs.lines().filter_map(|l| l.trim().parse().ok()).take(MAX_TERMINAL_PROCESSES).collect())
}
