//! Built-in resource limits: no terminal
//! can take the machine down.
//!
//! **With a systemd user manager that delegates cgroups** (Linux): every
//! holder runs in a transient scope of its own (`systemd-run --user --scope
//! -p Delegate=yes`) in one slice, [`SLICE`], which is capped at
//! [`MEMORY_SHARE`] percent of RAM unless the user set its `MemoryMax`
//! themselves; the daemon goes in that slice too when the command line
//! starts it. Inside its scope a holder moves itself into `holder/` and
//! gives each terminal a cgroup of its own, `terminal-<id>/`, with
//! `pids.max` at [`PROCESS_CAP`]; the program joins it between fork and
//! exec ([`BeforeExec`]), before it can start anything, so everything it
//! starts is capped with it. There is no per-terminal memory cap. Ending a
//! terminal ends its cgroup ([`TerminalCgroup::end`]: hangup, terminate,
//! then `cgroup.kill`, which no process that keeps forking can outrun).
//!
//! **Otherwise** (macOS, a container, no user manager or no delegation):
//! `RLIMIT_NPROC` is set on each program before exec, to [`PROCESS_CAP`] or
//! the limit it already had if that is lower. That cap counts every process
//! of the user, not only the terminal's, and there is no memory guard.
//!
//! There is no switch to turn the limits off; tests may only lower the cap.

mod cgroups;
mod systemd;

pub use cgroups::{CapWatch, Cgroups, KILL_WAIT, TerminalCgroup, kill_terminal_cgroup, leave_terminal_cgroup};
pub use systemd::Systemd;
use yori_proto::ProcessCap;

/// The most processes (and threads) one terminal may have at once.
pub const PROCESS_CAP: u32 = 4096;

/// The share of RAM, in percent, that everything in [`SLICE`] may use,
/// unless the slice's `MemoryMax` was set by someone else.
pub const MEMORY_SHARE: u32 = 80;

/// The systemd slice every holder, terminal and (when the command line
/// started it) daemon runs in.
pub const SLICE: &str = "yori.slice";

/// Names another slice than [`SLICE`], for a separate set of Yori
/// processes (the scenario harness gives each machine its own). The memory
/// guard applies to whichever slice it is.
pub use yori_proto::test_started::SLICE_VAR;

/// A cap asked for (tests ask for tiny ones) held to 1..=[`PROCESS_CAP`]:
/// it can only be lowered, never lifted.
pub fn checked_cap(cap: u32) -> u32 {
    cap.clamp(1, PROCESS_CAP)
}

/// `RLIMIT_NPROC` for a program: `cap`, or what this process has if that
/// is lower (soft and hard each). `None` if it can't be read.
pub fn nproc_limit(cap: u32) -> Option<(libc::rlim_t, libc::rlim_t)> {
    // SAFETY: a zeroed plain-data struct for getrlimit to fill.
    let mut now: libc::rlimit = unsafe { std::mem::zeroed() };
    // SAFETY: a valid resource and a writable rlimit.
    if unsafe { libc::getrlimit(libc::RLIMIT_NPROC, &mut now) } != 0 {
        return None;
    }
    let cap = libc::rlim_t::from(cap);
    let hard = now.rlim_max.min(cap);
    Some((now.rlim_cur.min(hard), hard))
}

/// How many processes and threads this user runs now, as `RLIMIT_NPROC`
/// counts them (by real user id, every thread included). `None` where
/// that can't be counted (then the cap is set as it is).
pub fn user_tasks() -> Option<u64> {
    imp::user_tasks()
}

/// How close to a per-user `RLIMIT_NPROC` of `soft` this user's `tasks`
/// may already be before setting it would block them: within an eighth of
/// it (512 of 4096), or over it.
pub fn too_close(tasks: u64, soft: libc::rlim_t) -> bool {
    tasks.saturating_add(soft / 8) >= soft
}

/// The cap a program gets without a cgroup, and why it has no cgroup:
/// `RLIMIT_NPROC` at `cap` (or the limit it has, if lower), unless this
/// user already runs so many processes and threads (`tasks`, from
/// [`user_tasks`]; tests give a count) that a per-user cap would make
/// their every fork fail ([`too_close`]): then Yori sets none, and says
/// why. A limit of the user's own below `cap` still applies (the program
/// inherits it): that is said too, never "no process cap".
pub fn rlimit_cap(cap: u32, why: &str, tasks: Option<u64>) -> (ProcessCap, Option<(libc::rlim_t, libc::rlim_t)>) {
    match blocked(cap, tasks) {
        Some(Blocked { tasks, own: Some(soft), .. }) => {
            let why = format!("{why}; {}", own_limit_kept(tasks, soft));
            return (ProcessCap::Rlimit { max: soft, why }, None);
        }
        Some(b) => return (ProcessCap::None { why: b.why() }, None),
        None => {}
    }
    match nproc_limit(cap) {
        Some((soft, hard)) => (ProcessCap::Rlimit { max: soft, why: why.to_string() }, Some((soft, hard))),
        None => (ProcessCap::None { why: format!("{why}, and RLIMIT_NPROC can't be read") }, None),
    }
}

/// A user too close to a per-user `RLIMIT_NPROC` for Yori to set one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blocked {
    /// The processes (and threads, where those count) they already run.
    pub tasks: u64,
    /// The cap Yori would set: `cap`, or their own limit if lower.
    pub soft: libc::rlim_t,
    /// Their own limit, when it is below `cap`: it still applies.
    pub own: Option<libc::rlim_t>,
}

impl Blocked {
    /// "you already run N processes and threads (a per-user cap of 4096
    /// would block you)", or, when their own lower limit stays, that.
    pub fn why(&self) -> String {
        match self.own {
            Some(own) => own_limit_kept(self.tasks, own),
            None => format!(
                "you already run {} {} (a per-user cap of {} would block you)",
                self.tasks,
                imp::COUNTED,
                self.soft
            ),
        }
    }
}

/// Their own `RLIMIT_NPROC` of `own` still applies; Yori sets none.
fn own_limit_kept(tasks: u64, own: libc::rlim_t) -> String {
    format!(
        "your own per-user limit of {own} still applies (you already run {tasks} {}, too close to it for Yori to \
         set one)",
        imp::COUNTED
    )
}

/// Whether a per-user `RLIMIT_NPROC` at `cap` (or the limit there is, if
/// lower) would block a user who already runs `tasks` processes (and
/// threads, where those count): `None` if it wouldn't or they weren't
/// counted.
pub fn blocked(cap: u32, tasks: Option<u64>) -> Option<Blocked> {
    blocked_with(cap, nproc_limit(cap), tasks)
}

/// [`blocked`], given the limit [`nproc_limit`] would give (for tests: no
/// test lowers its own process's limit).
fn blocked_with(cap: u32, limit: Option<(libc::rlim_t, libc::rlim_t)>, tasks: Option<u64>) -> Option<Blocked> {
    let (soft, _) = limit?;
    let tasks = tasks?;
    let own = (soft < libc::rlim_t::from(checked_cap(cap))).then_some(soft);
    too_close(tasks, soft).then_some(Blocked { tasks, soft, own })
}

/// What a program gets between fork and exec: its terminal's cgroup, its
/// `RLIMIT_NPROC`, or both. Built before the fork; [`BeforeExec::apply`]
/// is async-signal-safe.
#[derive(Debug, Default, Clone, Copy)]
pub struct BeforeExec {
    /// The terminal cgroup's `cgroup.procs`, open for writing.
    join: Option<std::os::fd::RawFd>,
    nproc: Option<(libc::rlim_t, libc::rlim_t)>,
}

impl BeforeExec {
    /// Join `cgroup` (whose descriptor must stay open until the program started).
    pub fn join(cgroup: &TerminalCgroup) -> BeforeExec {
        use std::os::fd::AsRawFd as _;
        BeforeExec { join: Some(cgroup.procs.as_raw_fd()), nproc: None }
    }

    /// Set `RLIMIT_NPROC` to `(soft, hard)`.
    pub fn nproc(limit: Option<(libc::rlim_t, libc::rlim_t)>) -> BeforeExec {
        BeforeExec { join: None, nproc: limit }
    }

    /// In the child, before exec: join the cgroup (writing `0` moves the
    /// writer) and set the rlimit. Async-signal-safe: no allocation, only
    /// system calls.
    pub fn apply(&self) -> std::io::Result<()> {
        if let Some(fd) = self.join {
            // SAFETY: a descriptor the parent opened and keeps open; a 1-byte buffer.
            if unsafe { libc::write(fd, b"0".as_ptr().cast(), 1) } != 1 {
                return Err(std::io::Error::last_os_error());
            }
        }
        if let Some((soft, hard)) = self.nproc {
            let limit = libc::rlimit { rlim_cur: soft, rlim_max: hard };
            // SAFETY: a valid resource and rlimit; lowering is always allowed.
            if unsafe { libc::setrlimit(libc::RLIMIT_NPROC, &limit) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
#[path = "limits/imp_linux.rs"]
mod imp;

#[cfg(not(target_os = "linux"))]
#[path = "limits/imp_other.rs"]
mod imp;

#[cfg(test)]
mod tests;
