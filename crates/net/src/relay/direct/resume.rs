//! Resuming a session whose way through the relay ended: at the
//! end that dialed, a relayed session whose dial ended, or a direct one whose
//! path died and whose move back failed, moves through a fresh dial of its
//! place by the move layer's `Resume`, until the other end would have idled it
//! out: nothing typed is lost or doubled. A refusal that says the session can't
//! be carried on ends it at once; any other is tried again after the resume
//! backoff, never starting so late that no attempt could be answered in time.

use crate::quic::ended::NO_SUCH_SESSION;
use crate::quic::moving::handover::{Redial, Unmoved, Way, move_to};
use crate::quic::moving::session::Session;
use crate::quic::{BROKEN, REFUSED, RESTARTING};
use crate::relay::place::Waiting;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;
use yori_proto::timers::Table;

/// The close codes of ours that end a resume, and the session with it: "no such
/// session" (5), a key the other end's daemon refused at admission (1, which
/// nothing else of a move's is closed with), a broken stream (4), and a daemon
/// restarting (3), whose session the client's reconnect for a restarting daemon
/// takes on.
const ENDS_A_RESUME: [u32; 4] = [NO_SUCH_SESSION, REFUSED, BROKEN, RESTARTING];

/// The close code of ours that ends an ordinary move, and the session with
/// it: "no such session" (5) alone. Any other refusal of a move straight
/// or back through the relay leaves the session where it was, and the
/// next path found moves it again: a move's other refusals are for now
/// (code 2), and a key its daemon no longer trusts (code 1) has its
/// session refused by that daemon apart.
pub(crate) const ENDS_A_MOVE: [u32; 1] = [NO_SUCH_SESSION];

/// Resume `session` through its place until `deadline`:
/// `Ok` once it moved, `Err` once no attempt is left, or one was answered
/// with what ends it (the session ended then too). Counted as waiting at
/// the place meanwhile, so the place comes back to its relay soon
/// (`_waiting`).
pub(crate) async fn resume(
    session: Arc<Session>,
    redial: Arc<Redial>,
    deadline: Instant,
    backoff: Arc<Mutex<ResumeBackoff>>,
    _waiting: Waiting,
) -> Result<(), Unmoved> {
    let least = yori_proto::timers::get().take_over_least;
    let mut wait = backoff.lock().unwrap().starts(Instant::now());
    loop {
        let start = Instant::now() + wait;
        if start + least > deadline {
            return Err(Unmoved::default());
        }
        tokio::time::sleep_until(start).await;
        let attempt = tokio::time::timeout_at(deadline, move_to(&session, &redial, Way::Relay)).await;
        let unmoved = match attempt {
            Ok(Ok(())) => {
                backoff.lock().unwrap().succeeded(Instant::now());
                return Ok(());
            }
            Ok(Err(unmoved)) => unmoved,
            Err(_) => {
                #[cfg(feature = "test-hooks")]
                session.resume_out_of_time();
                return Err(Unmoved::default());
            }
        };
        if ends_the_session(&session, &unmoved, &ENDS_A_RESUME) {
            return Err(unmoved);
        }
        wait = backoff.lock().unwrap().failed();
    }
}

/// A move answered `unmoved`: when it was closed with one of `ending`,
/// the session can't be carried on and ends with it, as the other end
/// said (true).
pub(crate) fn ends_the_session(session: &Session, unmoved: &Unmoved, ending: &[u32]) -> bool {
    let Some(close) = unmoved.closed_with.as_ref().filter(|close| closed_with_one_of(close, ending)) else {
        return false;
    };
    session.end_as(close.clone());
    true
}

/// Whether `close` has one of the codes `ending`.
fn closed_with_one_of(close: &quinn::ApplicationClose, ending: &[u32]) -> bool {
    u32::try_from(close.error_code.into_inner()).is_ok_and(|code| ending.contains(&code))
}

/// The waits between a session's resume attempts:
/// `relay_retry_first`, doubling to `take_over_retry_most`; and, kept until
/// `relay_stable` has passed since a resume succeeded, the wait it had
/// reached, doubled, so a dial that keeps ending soon after each resume is
/// resumed at most each longest wait.
#[derive(Debug)]
pub(crate) struct ResumeBackoff {
    first: Duration,
    most: Duration,
    stable: Duration,
    /// The wait before the next attempt that follows one that failed, or
    /// the next resume soon after a success.
    next: Duration,
    /// When a resume last succeeded.
    succeeded: Option<Instant>,
}

impl ResumeBackoff {
    pub(crate) fn new(timers: &Table) -> ResumeBackoff {
        let first = timers.relay_retry_first;
        ResumeBackoff {
            first,
            most: timers.take_over_retry_most,
            stable: timers.relay_stable,
            next: first,
            succeeded: None,
        }
    }

    /// A resume starts at `now`: how long its first attempt waits.
    pub(crate) fn starts(&mut self, now: Instant) -> Duration {
        match self.succeeded {
            Some(at) if now.saturating_duration_since(at) < self.stable => self.failed(),
            _ => {
                self.next = self.first;
                Duration::ZERO
            }
        }
    }

    /// An attempt failed: how long the next waits.
    pub(crate) fn failed(&mut self) -> Duration {
        let wait = self.next;
        self.next = (wait * 2).min(self.most);
        wait
    }

    /// A resume succeeded at `now`.
    pub(crate) fn succeeded(&mut self, now: Instant) {
        self.succeeded = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(code: u32) -> quinn::ApplicationClose {
        quinn::ApplicationClose { error_code: code.into(), reason: bytes::Bytes::new() }
    }

    #[test]
    fn no_such_session_a_refused_key_a_broken_stream_and_a_restart_end_a_resume_and_nothing_else_does() {
        for code in [NO_SUCH_SESSION, REFUSED, BROKEN, RESTARTING] {
            assert!(closed_with_one_of(&close(code), &ENDS_A_RESUME), "code {code} went on");
        }
        for code in [0, crate::quic::BUSY, 6] {
            assert!(!closed_with_one_of(&close(code), &ENDS_A_RESUME), "code {code} ended it");
        }
    }

    #[test]
    fn only_no_such_session_ends_an_ordinary_move() {
        assert!(closed_with_one_of(&close(NO_SUCH_SESSION), &ENDS_A_MOVE));
        for code in [0, REFUSED, crate::quic::BUSY, RESTARTING, BROKEN, 6] {
            assert!(!closed_with_one_of(&close(code), &ENDS_A_MOVE), "code {code} ended it");
        }
    }

    #[test]
    fn attempts_wait_one_second_then_double_to_eight() {
        let mut backoff = ResumeBackoff::new(&Table::REAL);
        let now = Instant::now();
        assert_eq!(backoff.starts(now), Duration::ZERO);
        let waits: Vec<u64> = (0..6).map(|_| backoff.failed().as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 8, 8, 8]);
    }

    #[test]
    fn a_dial_that_keeps_ending_soon_after_each_resume_is_resumed_at_most_each_eight_seconds() {
        let table = Table::REAL;
        let mut backoff = ResumeBackoff::new(&table);
        let mut now = Instant::now();
        let mut waits = Vec::new();
        for _ in 0..7 {
            let wait = backoff.starts(now);
            waits.push(wait.as_secs());
            now += wait;
            backoff.succeeded(now);
            now += Duration::from_millis(100);
        }
        assert_eq!(waits, [0, 1, 2, 4, 8, 8, 8]);
        // Once a resume has lasted the stable time, the next is at once.
        now += table.relay_stable;
        assert_eq!(backoff.starts(now), Duration::ZERO);
    }
}
