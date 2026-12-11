//! What a yielding controller knows of its path's delay: the round trip
//! with nothing queued (the base), and the queueing delay above it,
//! measured afresh after each change of the window.

use std::time::{Duration, Instant};

/// The fewest samples a measurement of a queue near the target is the
/// least of. Measured on a machine at load 24 on 12 CPUs, a path with
/// nothing queued: one sample was a median 4.5 ms over the base (14.6 ms
/// at the 99th percentile), the least of 32 a median 1.4 ms (3.4 ms), so
/// noise passes for that little queue at most. Through a relay, the least
/// of the 2 to 15 samples of one round trip read 1.3 to 7 ms with nothing
/// queued, and a forward held there crawled for seconds (gate M8f, Open
/// during build row 1).
const SAMPLES: u64 = 32;

/// A path's round trips, as samples come.
///
/// **The base** is the least round trip of the current slowdown cycle and
/// the one before it ([`Delays::new_cycle`]). Every slowdown holds the
/// window at its least for two round trips, which empties this
/// connection's own queue, so what it queued itself never counts as base:
/// the base can't creep up. A path that grew longer is learned once two
/// cycles have passed since its last shorter sample.
///
/// **A measurement** is the least sample from a moment on
/// ([`Delays::measure_from`]), over at least a quarter round trip and
/// [`SAMPLES`] samples: noise only ever adds to a round trip (a busy
/// machine, a radio's retries), so the least of enough samples is what
/// the queue alone adds. Fewer samples, over a whole round trip, tell
/// room (a queue that reads empty: noise only ever hides room) and a
/// queue far over the target (taking noise for one costs a cut; waiting
/// on a real one, a keystroke waits in it). A queue between those waits
/// for [`SAMPLES`], however many round trips they take (a window of a
/// few packets, a slow link). Measuring from a round trip after the
/// window last changed means every sample is of a packet sent under the
/// window as it is now: a measurement never mixes in the queue a window
/// before it built.
#[derive(Clone, Debug)]
pub(super) struct Delays {
    /// The least round trip of the cycle before this one, and of this one.
    cycles: [Option<Duration>; 2],
    telling: Telling,
    /// Samples before this don't count toward the measurement.
    from: Instant,
    measuring: Option<Measuring>,
}

/// What a measurement of fewer than [`SAMPLES`] tells, over a whole round
/// trip.
#[derive(Clone, Copy, Debug)]
pub(super) struct Telling {
    /// A queue under this: room.
    pub(super) room: Duration,
    /// A queue over this.
    pub(super) far_over: Duration,
}

/// A measurement under way.
#[derive(Clone, Copy, Debug)]
struct Measuring {
    first: Instant,
    least: Duration,
    samples: u64,
}

impl Delays {
    /// Delays measured from `now`, a measurement of few samples telling
    /// what `telling` says.
    pub(super) fn new(now: Instant, telling: Telling) -> Delays {
        Delays { cycles: [None, None], telling, from: now, measuring: None }
    }

    /// A round trip of `rtt` measured at `now`.
    pub(super) fn sample(&mut self, now: Instant, rtt: Duration) {
        let least = &mut self.cycles[1];
        *least = Some(least.map_or(rtt, |least| least.min(rtt)));
        if now < self.from {
            return;
        }
        let measuring = self.measuring.get_or_insert(Measuring { first: now, least: rtt, samples: 0 });
        measuring.least = measuring.least.min(rtt);
        measuring.samples += 1;
    }

    /// Measure again, from the samples that come at `from` and after.
    pub(super) fn measure_from(&mut self, from: Instant) {
        (self.from, self.measuring) = (from, None);
    }

    /// The queueing delay measured, once there is enough to tell at `now`
    /// with the round trip smoothed to `round_trip`.
    pub(super) fn measured(&self, now: Instant, round_trip: Duration) -> Option<Duration> {
        let Measuring { first, least, samples } = self.measuring?;
        let span = now.saturating_duration_since(first);
        let queued = least.saturating_sub(self.base().unwrap_or(least));
        let Telling { room, far_over } = self.telling;
        let told_by_few = span >= round_trip && (queued < room || queued > far_over);
        let enough = span >= round_trip / 4 && (samples >= SAMPLES || told_by_few);
        enough.then_some(queued)
    }

    /// Tests: from when samples count toward the measurement.
    #[cfg(test)]
    pub(super) fn measuring_from(&self) -> Instant {
        self.from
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
}
