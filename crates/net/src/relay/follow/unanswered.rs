//! When a take-over for a relay that stopped answering starts: at once, unless
//! the last take-over was one for the relay not answering, proved less than
//! `relay_stable` ago; then after a gap of `relay_retry_first`, doubling each
//! time that repeats, up to `take_over_retry_most`. A take-over for a local
//! move resets the gap. So a relay that takes take-overs and then withholds its
//! answers is taken over at most once each longest gap.

use std::time::Duration;
use tokio::time::Instant;
use yori_proto::timers::Table;

/// Why a connection to a relay is taken over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    /// The machine moved: its own addresses or networks changed.
    Moved,
    /// The relay stopped answering.
    Unanswered,
}

pub(crate) struct UnansweredBackoff {
    first: Duration,
    most: Duration,
    stable: Duration,
    /// When the last take-over was proved, if it was one for the relay
    /// not answering.
    last_unanswered: Option<Instant>,
    /// The gap before the next such take-over, should it repeat.
    gap: Duration,
}

impl UnansweredBackoff {
    pub(crate) fn new(timers: &Table) -> UnansweredBackoff {
        let first = timers.relay_retry_first;
        UnansweredBackoff {
            first,
            most: timers.take_over_retry_most,
            stable: timers.relay_stable,
            last_unanswered: None,
            gap: first,
        }
    }

    /// How long a take-over for the relay not answering, asked for at
    /// `now`, waits before it starts.
    pub(crate) fn wait(&self, now: Instant) -> Duration {
        match self.last_unanswered {
            Some(proved) if now.saturating_duration_since(proved) < self.stable => self.gap,
            _ => Duration::ZERO,
        }
    }

    /// A take-over for `why` was proved at `now`, having waited `waited`
    /// before it started.
    pub(crate) fn proved(&mut self, why: Why, waited: Duration, now: Instant) {
        match why {
            Why::Moved => (self.last_unanswered, self.gap) = (None, self.first),
            Why::Unanswered => {
                self.gap = if waited.is_zero() { self.first } else { (waited * 2).min(self.most) };
                self.last_unanswered = Some(now);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relay_unanswered_again_within_the_stable_time_waits_one_second_then_two_and_at_most_eight() {
        let table = Table::REAL;
        let mut backoff = UnansweredBackoff::new(&table);
        let mut now = Instant::now();
        let mut waits = Vec::new();
        for _ in 0..7 {
            let wait = backoff.wait(now);
            waits.push(wait.as_secs());
            now += wait;
            backoff.proved(Why::Unanswered, wait, now);
            now += Duration::from_secs(5);
        }
        assert_eq!(waits, [0, 1, 2, 4, 8, 8, 8]);
        // Unanswered once the stable time has passed: at once, and from
        // the first gap after.
        now += table.relay_stable;
        assert_eq!(backoff.wait(now), Duration::ZERO);
        backoff.proved(Why::Unanswered, Duration::ZERO, now);
        assert_eq!(backoff.wait(now + Duration::from_secs(1)), table.relay_retry_first);
    }

    #[test]
    fn local_moves_leave_no_gap() {
        let mut backoff = UnansweredBackoff::new(&Table::REAL);
        let mut now = Instant::now();
        for _ in 0..3 {
            let wait = backoff.wait(now);
            backoff.proved(Why::Unanswered, wait, now + wait);
            now += wait + Duration::from_secs(1);
        }
        assert!(backoff.wait(now) > Duration::ZERO);
        for _ in 0..10 {
            backoff.proved(Why::Moved, Duration::ZERO, now);
            now += Duration::from_secs(1);
        }
        assert_eq!(backoff.wait(now), Duration::ZERO, "a rebinding after local moves is taken over at once");
        backoff.proved(Why::Unanswered, Duration::ZERO, now);
        assert_eq!(backoff.wait(now), Table::REAL.relay_retry_first, "and the gap starts again from the first");
    }
}
