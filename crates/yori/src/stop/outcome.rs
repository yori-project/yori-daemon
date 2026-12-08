//! How a stop ended, and what `yori stop` says of it: on stdout for a
//! daemon stopped or none running, on stderr, exiting 1, for the rest.
//! Every line names the pid involved, and a refusal says that nothing was
//! signalled.

use super::Home;
use super::service_line::ServiceLine;
use std::time::Duration;

/// How a stop ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Outcome {
    /// The daemon `pid` exited and the home's lock is free; its service
    /// manager, if it started it, starts it again as `service` says.
    Stopped { pid: u32, service: Option<ServiceLine> },
    /// Nothing holds the lock and nothing listens.
    NotRunning,
    /// Refused before any signal.
    Refused(Refusal),
    /// Signalled, the daemon didn't end as a stop must.
    NotStopped(NotStopped),
}

/// Why nothing was signalled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Refusal {
    /// The lock is held (by `holder`, if it names one) but nothing took a
    /// connection within the wait.
    NotServing { holder: Option<u32> },
    /// The process listening isn't the one the lock names.
    Disagree { listener: u32, holder: Option<u32> },
    /// Something listens with nothing holding the lock.
    ListenerWithoutLock { listener: u32 },
    /// The daemon runs as another user.
    AnotherUsers { pid: u32, uid: u32 },
}

/// How a signalled daemon didn't stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NotStopped {
    /// It still held the home at the end of the wait.
    DidntStop { pid: u32 },
    /// It let go of the home but its process still ran.
    LetGoButRunning { pid: u32 },
    /// It stopped, and another daemon already holds the home.
    AnotherDaemon { pid: u32, another: u32 },
    /// It exited, and the lock was still held at the end of the wait.
    StillHeld { pid: u32 },
}

impl Outcome {
    /// Whether it ends `yori stop` with 0, said on stdout.
    pub(super) fn is_success(&self) -> bool {
        matches!(self, Outcome::Stopped { .. } | Outcome::NotRunning)
    }

    /// What `yori stop` says of it, for `home`, `wait` being the time each
    /// wait had.
    pub(super) fn said(&self, home: &Home, wait: Duration) -> String {
        match self {
            Outcome::Stopped { pid, service } => stopped(*pid, service.as_ref()),
            Outcome::NotRunning => format!("no daemon running in {}", home.dir.display()),
            Outcome::Refused(refusal) => refusal.said(home, wait),
            Outcome::NotStopped(not) => not.said(home, wait),
        }
    }
}

impl Refusal {
    fn said(&self, home: &Home, wait: Duration) -> String {
        let (dir, lock, socket) = (home.dir.display(), home.lock.display(), home.socket.display());
        match self {
            Refusal::NotServing { holder } => format!(
                "a daemon holds {lock} (pid {}) but hasn't taken a connection on {socket} for {} s, so nothing was \
                 signalled: it may be starting, handing over or stuck (see {})",
                pid_named(*holder),
                wait.as_secs(),
                home.dir.join(crate::home::LOG).display()
            ),
            Refusal::Disagree { listener, holder } => format!(
                "the process listening on {socket} (pid {listener}) isn't the one holding {lock} (pid {}), so \
                 nothing was signalled",
                pid_named(*holder)
            ),
            Refusal::ListenerWithoutLock { listener } => {
                format!(
                    "a process (pid {listener}) listens on {socket} but nothing holds {lock}, so nothing was signalled"
                )
            }
            Refusal::AnotherUsers { pid, uid } => {
                format!("the daemon of {dir} (pid {pid}) runs as another user (uid {uid}): only that user can stop it")
            }
        }
    }
}

impl NotStopped {
    fn said(&self, home: &Home, wait: Duration) -> String {
        let (dir, lock, secs) = (home.dir.display(), home.lock.display(), wait.as_secs());
        match self {
            NotStopped::DidntStop { pid } => format!(
                "the daemon (pid {pid}) was asked to stop but still holds {dir} {secs} s later (see {}); kill -KILL \
                 {pid} ends it, and its terminals keep running in their holders even so",
                home.dir.join(crate::home::LOG).display()
            ),
            NotStopped::LetGoButRunning { pid } => format!(
                "the daemon (pid {pid}) let go of {dir} but its process still runs {secs} s later: a daemon started now \
                 may find its holders busy until it exits"
            ),
            NotStopped::AnotherDaemon { pid, another } => format!(
                "the daemon (pid {pid}) stopped, but another (pid {another}) already holds {dir}: something started \
                 it again, such as an open Yori app or a service manager"
            ),
            NotStopped::StillHeld { pid } => {
                format!("the daemon (pid {pid}) exited, but {lock} was still held {secs} s later")
            }
        }
    }
}

/// The stopped line, and the service line after it.
fn stopped(pid: u32, service: Option<&ServiceLine>) -> String {
    let stopped = format!(
        "stopped the daemon (pid {pid}); its terminals keep running in their holders, and the next yori command \
         starts a daemon again (an open Yori app does too)"
    );
    match service {
        Some(line) => format!("{stopped}\n{}", line.said()),
        None => stopped,
    }
}

/// The pid the lock names, or `unknown` when it names none (a lock held by
/// something that wrote no pid).
fn pid_named(holder: Option<u32>) -> String {
    holder.map_or_else(|| "unknown".to_string(), |pid| pid.to_string())
}
