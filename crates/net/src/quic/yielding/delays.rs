//! What a yielding controller knows of its path's delay: the round trip
//! with nothing queued (the base), the round trip now, filtered of noise,
//! and so the queueing delay between them.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The fewest samples the round trip now is the least of, however long
/// they took to come. Measured on a machine at load 24 on 12 CPUs, a
/// path with nothing queued at all: one sample was a median 4.5 ms over
/// the base (14.6 ms at the 99th percentile), the least of 32 a median
/// 1.4 ms (3.4 ms), so noise passes for that little queue at most.
pub(super) const RECENT_FEWEST: u64 = 32;

/// The most recent samples kept for the round trip now. Past it the
/// oldest goes, which can only raise the round trip now, so a flood of
/// samples makes the controller yield more, never less.
const RECENT_MOST: usize = 256;

/// A path's round trips, as samples come.
///
/// **The base** is the least round trip of the current slowdown cycle and
/// the one before it ([`Delays::new_cycle`]). Every slowdown holds the
/// window at its least for two round trips, which empties this
/// connection's own queue, so what it queued itself never counts as base:
/// the base can't creep up. A path that grew longer (a relay's path in
/// place of a direct one beneath the connection, a new route) is learned
/// within two cycles, when its last shorter sample has aged out.
///
/// **The round trip now** is the least sample of the last quarter round
/// trip, and of the last [`RECENT_FEWEST`] samples when that is longer.
/// Noise only ever adds to a round trip (a busy machine, a radio's
/// retries), so the least of enough samples is what the queue alone adds,
/// and a jittery path isn't taken for a queue as long as some of them
/// come through clean. A small window sends few samples a round trip, so
/// its least spans longer: a queue shows later, but it is one the window
/// hardly adds to.
#[derive(Clone, Debug, Default)]
pub(super) struct Delays {
    /// The least round trip of the cycle before this one, and of this one.
    cycles: [Option<Duration>; 2],
    /// The recent samples, each with when it came and its number,
    /// rising: a sample takes the place of every earlier one that was
    /// longer, so the first is the least.
    recent: VecDeque<Recent>,
    /// How many samples there have been.
    samples: u64,
}

#[derive(Clone, Copy, Debug)]
struct Recent {
    at: Instant,
    number: u64,
    rtt: Duration,
}

impl Delays {
    /// A round trip of `rtt` measured at `now`, the connection's smoothed
    /// round trip being `smoothed`.
    pub(super) fn sample(&mut self, now: Instant, rtt: Duration, smoothed: Duration) {
        let least = &mut self.cycles[1];
        *least = Some(least.map_or(rtt, |least| least.min(rtt)));
        while self.recent.back().is_some_and(|back| back.rtt >= rtt) {
            self.recent.pop_back();
        }
        self.recent.push_back(Recent { at: now, number: self.samples, rtt });
        self.samples += 1;
        let span = smoothed / 4;
        let stale = |first: &Recent| {
            now.saturating_duration_since(first.at) > span && self.samples - first.number > RECENT_FEWEST
        };
        while self.recent.len() > 1 && self.recent.front().is_some_and(stale) {
            self.recent.pop_front();
        }
        if self.recent.len() > RECENT_MOST {
            self.recent.pop_front();
        }
    }

    /// A slowdown begins: what is measured from now is a new cycle's, and
    /// the cycle before the last no longer counts toward the base.
    pub(super) fn new_cycle(&mut self) {
        self.cycles = [self.cycles[1], None];
    }

    /// The round trip with nothing queued: `None` before any sample.
    pub(super) fn base(&self) -> Option<Duration> {
        self.cycles.iter().flatten().min().copied()
    }

    /// How much longer the round trip is now than the base.
    pub(super) fn queueing(&self) -> Option<Duration> {
        let least = self.recent.front()?;
        Some(least.rtt.saturating_sub(self.base()?))
    }
}
