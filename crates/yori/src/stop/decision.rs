//! What one look at the home decides: the decision table of finding the
//! daemon, a pure function of what was read, apart from the reading
//! ([`super::looking`]).
//!
//! A daemon binds its socket only after writing its pid into the lock, and
//! one handing over removes its socket before the next binds, so a
//! listener the lock names is the daemon holding it. They disagree only
//! when one daemon replaced another between a look's reading of the lock
//! and its connecting, so a disagreement is looked at once more, then
//! refused ([`once_more_before_refusing`]). A lock held with nothing
//! listening, or a listener that hasn't taken the look's connection yet,
//! is a daemon starting, handing over or stopping, so it is looked at
//! again until the time is up.

use super::outcome::{Outcome, Refusal};

/// What a look read of `daemon.lock`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LockSeen {
    /// Missing, or nobody holds it.
    Free,
    /// Held, naming this pid, or none (its text isn't a pid yet).
    Held(Option<u32>),
}

/// What a look found listening on `daemon.sock`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ListenerSeen {
    /// No socket file, or nothing listens on it.
    Nothing,
    /// A process listens: its pid and uid, as the kernel says, and whether
    /// it took the look's half-closed connection and closed it, which only
    /// a daemon serving does.
    Listens { pid: u32, uid: u32, accepted: bool },
}

/// One look at the home.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Look {
    pub lock: LockSeen,
    pub listener: ListenerSeen,
}

/// Whether the wait for the daemon to serve has time left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Time {
    Left,
    Up,
}

/// What to do after a look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Decision {
    /// Look again, a moment later.
    LookAgain,
    /// Wait, on this look's connection, for the listener to take it.
    WaitForClose,
    /// The daemon: this pid, of this user, holds the lock, listens and
    /// took the connection.
    Found(u32),
    /// Nothing to signal: not running, or refused.
    Done(Outcome),
}

/// Decide on `look`, made by the user `me`, with `time` left or not.
pub(super) fn decide(look: &Look, me: u32, time: Time) -> Decision {
    match look.lock {
        LockSeen::Free => decide_free(look.listener),
        LockSeen::Held(holder) => decide_held(holder, look.listener, me, time),
    }
}

/// Nobody holds the lock: nothing runs, unless something listens anyway.
fn decide_free(listener: ListenerSeen) -> Decision {
    match listener {
        ListenerSeen::Nothing => Decision::Done(Outcome::NotRunning),
        ListenerSeen::Listens { pid, .. } => {
            Decision::Done(Outcome::Refused(Refusal::ListenerWithoutLock { listener: pid }))
        }
    }
}

/// The lock is held by `holder` (its pid, if written).
fn decide_held(holder: Option<u32>, listener: ListenerSeen, me: u32, time: Time) -> Decision {
    let ListenerSeen::Listens { pid, uid, accepted } = listener else {
        return not_yet(time, Outcome::Refused(Refusal::NotServing { holder }));
    };
    if uid != me {
        return Decision::Done(Outcome::Refused(Refusal::AnotherUsers { pid, uid }));
    }
    match holder {
        Some(holder) if holder == pid => serving(pid, accepted, time),
        Some(holder) => Decision::Done(Outcome::Refused(Refusal::Disagree { listener: pid, holder: Some(holder) })),
        // A daemon writes its pid right after taking the lock.
        None => not_yet(time, Outcome::Refused(Refusal::Disagree { listener: pid, holder: None })),
    }
}

/// The holder `pid` listens: found once it took the connection.
fn serving(pid: u32, accepted: bool, time: Time) -> Decision {
    match (accepted, time) {
        (true, _) => Decision::Found(pid),
        (false, Time::Left) => Decision::WaitForClose,
        (false, Time::Up) => Decision::Done(Outcome::Refused(Refusal::NotServing { holder: Some(pid) })),
    }
}

/// Look again while there is time; once it is up, `then`.
fn not_yet(time: Time, then: Outcome) -> Decision {
    match time {
        Time::Left => Decision::LookAgain,
        Time::Up => Decision::Done(then),
    }
}

/// Which look this is, of those that saw a listener the lock doesn't name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Looked {
    First,
    Again,
}

/// `decision`, unless it refuses a listener the lock doesn't name on the
/// first look that saw one: a look reads the lock, then connects, and one
/// daemon may replace another between the two.
pub(super) fn once_more_before_refusing(decision: Decision, looked: Looked) -> Decision {
    match (&decision, looked) {
        (Decision::Done(Outcome::Refused(Refusal::Disagree { .. })), Looked::First) => Decision::LookAgain,
        _ => decision,
    }
}

#[cfg(test)]
mod tests;
