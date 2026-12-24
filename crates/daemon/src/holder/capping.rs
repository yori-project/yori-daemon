//! How a holder caps its terminals' processes: a cgroup of its own for each
//! terminal in a delegated scope, else `RLIMIT_NPROC`, and the cap each program
//! gets, told to the daemon.

use super::{Held, Holder, kill_grace, program, random_instance};
use crate::log::{Log, log};
use crate::platform::limits::{self, BeforeExec, CapWatch, Cgroups, TerminalCgroup};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::watch;
use yori_proto::holder::{self as hp, ProcessCap, TerminalLimits};

/// How a holder caps its terminals' processes.
pub(super) struct Capping {
    /// Each terminal's cap ([`limits::PROCESS_CAP`], lower in tests).
    cap: u32,
    /// Its scope, divided into one cgroup per terminal; or why it has none
    /// (then programs get `RLIMIT_NPROC`).
    cgroups: std::result::Result<Cgroups, String>,
    /// Notices a terminal hitting its cap (cgroups only).
    pub(super) watch: Option<CapWatch>,
    /// How many processes and threads the user runs now
    /// ([`limits::user_tasks`]; tests give a count): without cgroups, a
    /// user already near the cap gets none ([`limits::rlimit_cap`]).
    /// Counted only off the async threads (it reads every process's
    /// status): when the holder starts and before each program starts.
    tasks: Tasks,
    /// The last count, for the cap new terminals get as the daemon is told
    /// it ([`Holder::default_cap`]), which must not stall the connection.
    counted: Mutex<Option<u64>>,
}

/// What a holder runs: a terminal's program, or an exec ([`exec`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Program {
    Terminal,
    Exec,
}

impl Program {
    fn word(self) -> &'static str {
        match self {
            Program::Terminal => "terminal",
            Program::Exec => "exec",
        }
    }
}

impl Capping {
    /// How a new program (terminal `id`'s, or exec `id`) is capped: its own
    /// cgroup if the holder has them, otherwise `RLIMIT_NPROC`; and what it
    /// gets between fork and exec. Blocking (without cgroups it counts the
    /// user's processes).
    pub(super) fn for_program(
        &self,
        program: Program,
        id: u64,
        log: &Log,
    ) -> (ProcessCap, Option<TerminalCgroup>, BeforeExec) {
        let what = program.word();
        let (cap, cgroup, nproc) = match &self.cgroups {
            Ok(cgroups) => {
                let made = match program {
                    Program::Terminal => cgroups.terminal(id, self.cap),
                    Program::Exec => cgroups.exec(id, self.cap),
                };
                match made {
                    Ok(cgroup) => (ProcessCap::Cgroup { max: self.cap }, Some(cgroup), None),
                    Err(why) => {
                        let why = format!("its cgroup couldn't be made: {why}");
                        log!(log, "yori holder: {what} {id}: {why}; it gets RLIMIT_NPROC instead");
                        let (cap, nproc) = limits::rlimit_cap(self.cap, &why, self.count());
                        (cap, None, nproc)
                    }
                }
            }
            Err(why) => {
                let (cap, nproc) = limits::rlimit_cap(self.cap, why, self.count());
                (cap, None, nproc)
            }
        };
        if let ProcessCap::None { why } = &cap {
            log!(log, "yori holder: {what} {id}: no process cap: {why}");
        }
        let before = match &cgroup {
            Some(cgroup) => BeforeExec::join(cgroup),
            None => BeforeExec::nproc(nproc),
        };
        (cap, cgroup, before)
    }

    /// Count the user's processes and threads now (blocking), and keep it.
    fn count(&self) -> Option<u64> {
        let n = (self.tasks)();
        *self.counted.lock().unwrap() = n;
        n
    }
}

/// Counts the user's processes and threads ([`limits::user_tasks`]).
pub type Tasks = fn() -> Option<u64>;

/// Why an in-process holder has no cgroups.
pub(super) const IN_PROCESS: &str = "the holder runs inside another program (a test or an in-process machine), \
                          not in a systemd scope of its own";

/// How `yori holder` was asked to cap its terminals.
#[derive(Debug, Clone)]
pub struct Limiting {
    /// Each terminal's process cap; held to at most [`limits::PROCESS_CAP`].
    pub cap: u32,
    /// `Ok`: it was started in a delegated systemd scope and divides it
    /// into cgroups. `Err`: why it wasn't (then: `RLIMIT_NPROC`).
    pub cgroup: std::result::Result<(), String>,
}

pub(super) struct Origin<'a> {
    pub(super) version: &'a str,
    pub(super) build: &'a str,
    pub(super) home: Option<std::path::PathBuf>,
}

impl Holder {
    pub(super) fn capped(
        origin: Origin<'_>,
        cap: u32,
        cgroups: std::result::Result<Cgroups, String>,
        tasks: Tasks,
        log: Log,
    ) -> Arc<Holder> {
        // Only the fallback needs the count; once now, before any connection.
        let counted = if cgroups.is_err() { tasks() } else { None };
        Arc::new_cyclic(|me: &Weak<Holder>| {
            let me = me.clone();
            let watch = match &cgroups {
                Ok(_) => match CapWatch::start(move |id| {
                    if let Some(holder) = me.upgrade() {
                        holder.check_cap(id);
                    }
                }) {
                    Ok(w) => Some(w),
                    Err(e) => {
                        // Still seen when the daemon connects, and when the terminal ends.
                        log!(log, "yori holder: terminals hitting their cap are noticed late: {e}");
                        None
                    }
                },
                Err(_) => None,
            };
            let prober = program::Prober::start().unwrap_or_else(|e| {
                log!(log, "yori holder: terminals' programs won't be told: {e}");
                program::Prober::none()
            });
            Holder {
                prober,
                home: origin.home,
                version: origin.version.into(),
                build: origin.build.into(),
                log,
                instance: random_instance(),
                terminals: Mutex::new(BTreeMap::new()),
                execs: Mutex::new(BTreeMap::new()),
                starting: Mutex::new(BTreeMap::new()),
                connections: AtomicU64::new(0),
                finished: watch::channel(false).0,
                connected: watch::channel(false).0,
                daemons: Arc::new(Mutex::new(Vec::new())),
                capping: Capping { cap: limits::checked_cap(cap), cgroups, watch, tasks, counted: Mutex::new(counted) },
                limits_changed: watch::channel(()).0,
                kill_grace: Mutex::new(kill_grace()),
                nudge_hold: Mutex::new(None),
            }
        })
    }

    /// Terminal `id` may have hit its cap: if it did (for the first time),
    /// tell the daemon.
    fn check_cap(&self, id: u64) {
        if let Some(t) = self.get(id)
            && t.check_hit()
        {
            self.limits_changed.send_replace(());
        }
    }

    /// The cap new terminals get.
    fn default_cap(&self) -> ProcessCap {
        match &self.capping.cgroups {
            Ok(_) => ProcessCap::Cgroup { max: self.capping.cap },
            Err(why) => limits::rlimit_cap(self.capping.cap, why, *self.capping.counted.lock().unwrap()).0,
        }
    }

    /// Its limits, for the daemon.
    pub(super) fn limits(&self) -> hp::Limits {
        let terminals: Vec<Arc<Held>> = self.terminals.lock().unwrap().values().cloned().collect();
        let terminals = terminals
            .iter()
            .map(|t| {
                t.check_hit();
                TerminalLimits { id: t.id, cap: t.cap.clone(), hit: t.hit.load(Ordering::SeqCst) }
            })
            .collect();
        hp::Limits { cap: self.default_cap(), terminals }
    }
}
