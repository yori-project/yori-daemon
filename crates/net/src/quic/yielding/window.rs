//! The decisions of a yielding controller, apart from quinn: how big its
//! window is after each batch of acknowledgements and each loss.

use super::delays::{Delays, Telling};
use std::time::{Duration, Instant};

/// The least window, in packets: what a slowdown holds it at, and what
/// it never goes below.
const LEAST_PACKETS: u64 = 2;

/// The window a connection starts with, in packets, as quinn's own
/// controllers do.
const INITIAL_PACKETS: u64 = 10;

/// Below this part of the target the queue reads as empty: the path has
/// room the delay can't tell the size of. Probing ends once it reads
/// more. A measurement of a few samples tells it ([`Delays`]).
const EMPTY_BELOW: (u32, u32) = (1, 4);

/// Over this many times the target, the queue is far over it: under
/// that, a reading's noise is as big as the excess. A measurement of a
/// few samples tells a queue this far over ([`Delays`]).
const FAR_OVER: u32 = 2;

/// A cut by the excess takes this connection's queue to the target (or
/// by half the window): one that leaves more than this part of the
/// excess, the queue [far over](FAR_OVER) the target, didn't shrink it,
/// and the queue isn't this connection's.
const NOT_OURS_ABOVE: (u32, u32) = (3, 4);

/// How long after the window grows by more than a step (a probe, or
/// back to a window it held) its measurement starts, in quarter round
/// trips: a round trip for what is sent under it to come back, and three
/// quarters more for all of the window's new packets to have gone (paced
/// over about that) and the queue they build to be all there. Measured
/// from a round trip on, a probe read 5 ms of a 75 ms queue; a window
/// that read too little was held, every return to it read too little
/// again, and the cut after it, too small, left the queue growing, which
/// read as another flow's: on a clean path a forward slowed down every
/// half second and carried a third of the link (simulated).
const GROWN_MEASURED_AFTER: u32 = 7;

/// How many measurements in a row read the queue empty, with the window
/// full, before the window probes again: one may be a lucky few samples.
const EMPTY_TO_PROBE: u32 = 2;

/// How long a slowdown holds the window at its least, in round trips:
/// one for what was in flight to arrive, one for what is sent then to
/// come back with the base.
const SLOWDOWN_ROUND_TRIPS: u32 = 2;

/// How long after the first probe ends the first slowdown comes, in
/// round trips: soon, so a base measured while another flow's queue
/// stood is measured again.
const FIRST_SLOWDOWN_AFTER: u32 = 2;

/// How much longer than a slowdown lasted the next one waits: slowed a
/// twentieth of the time at most. LEDBAT++ waits nine times as long, but
/// a slowdown costs about three quarters of the link while it lasts, and
/// a forward is to carry at least nine tenths of what an ordinary
/// connection does (gate M8f, Q5).
const SLOWDOWN_SPACING: u32 = 19;

/// What a batch of acknowledgements, one ACK frame's, says.
#[derive(Clone, Copy, Debug)]
pub(super) struct Acks {
    pub(super) now: Instant,
    /// Bytes newly acknowledged.
    pub(super) bytes: u64,
    /// The shortest round trip of the packets acknowledged: the newest's,
    /// which waited least for the acknowledgement.
    pub(super) rtt: Option<Duration>,
    /// Whether the window was full when they came, so a bigger one would
    /// have been used.
    pub(super) limited: bool,
    /// The connection's smoothed round trip.
    pub(super) smoothed: Duration,
}

/// A yielding controller's window, and what decides it.
#[derive(Clone, Debug)]
pub(super) struct Window {
    target: Duration,
    mtu: u64,
    bytes: u64,
    phase: Phase,
    delays: Delays,
    /// The round trip as last told.
    round_trip: Duration,
    /// Packets sent until now are of a loss already answered.
    recovering_from: Instant,
    /// Whether any acknowledgement since the last measurement came with
    /// the window full.
    limited: bool,
    /// When the next slowdown begins.
    next_slowdown: Option<Instant>,
    /// The biggest window measured to queue nothing since the last loss,
    /// or scheduled slowdown with the queue within the target: one a
    /// window cut since may double back to once the queue reads empty.
    held: u64,
    /// How many measurements in a row read the queue empty with the
    /// window full.
    empty: u32,
    /// What the queue read when the window was last cut by its excess,
    /// until the measurement after.
    cut_at: Option<Duration>,
}

#[derive(Clone, Copy, Debug)]
enum Phase {
    /// Growing by half the window each measurement, the path's room
    /// unknown: the connection's first, or once the queue reads empty.
    Probing,
    /// Doubling back by what is acknowledged to `ceiling`, a window that
    /// queued nothing. `slowdown`: when the slowdown it follows began.
    Returning { ceiling: u64, slowdown: Option<Instant> },
    /// Holding the queue at the target.
    Steady,
    /// Held at the least window until `until`, then returning to `saved`.
    Slowed { began: Instant, until: Instant, saved: u64 },
}

impl Window {
    pub(super) fn new(target: Duration, now: Instant, mtu: u16) -> Window {
        let mtu = u64::from(mtu);
        Window {
            target,
            mtu,
            bytes: INITIAL_PACKETS * mtu,
            phase: Phase::Probing,
            delays: Delays::new(
                now,
                Telling { room: target * EMPTY_BELOW.0 / EMPTY_BELOW.1, far_over: target * FAR_OVER },
            ),
            round_trip: Duration::ZERO,
            recovering_from: now,
            limited: false,
            next_slowdown: None,
            held: 0,
            empty: 0,
            cut_at: None,
        }
    }

    /// Tests: a window of `bytes` held steady at `now` on a path whose
    /// base is `base`, the round trip smoothed to it too, its next
    /// slowdown a minute off, measuring from a round trip on, as after a
    /// step.
    #[cfg(test)]
    pub(super) fn held_steady(target: Duration, now: Instant, mtu: u16, bytes: u64, base: Duration) -> Window {
        let mut window = Window::new(target, now, mtu);
        window.delays.sample(now, base);
        window.delays.measure_from(now + base);
        window.round_trip = base;
        (window.bytes, window.phase) = (bytes, Phase::Steady);
        window.next_slowdown = Some(now + Duration::from_secs(60));
        window
    }

    /// How many bytes may be in flight.
    pub(super) fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Tests: from when the measurement under way counts samples, which
    /// moves each time the window acts on one.
    #[cfg(test)]
    pub(super) fn measuring_from(&self) -> Instant {
        self.delays.measuring_from()
    }

    pub(super) fn initial(&self) -> u64 {
        INITIAL_PACKETS * self.mtu
    }

    pub(super) fn mtu_is(&mut self, mtu: u16) {
        self.mtu = u64::from(mtu);
        self.bytes = self.bytes.max(self.least());
    }

    /// A batch of acknowledgements came.
    pub(super) fn acked(&mut self, acks: Acks) {
        if self.round_trip.is_zero() {
            // The first packets never queue, whatever the window: measure
            // from when those sent with the round trip known come back.
            self.delays.measure_from(acks.now + acks.smoothed);
        }
        self.round_trip = acks.smoothed;
        if let Some(rtt) = acks.rtt {
            self.delays.sample(acks.now, rtt);
        }
        self.limited |= acks.limited;
        match self.phase {
            Phase::Slowed { began, until, saved } if acks.now >= until => {
                self.phase = Phase::Returning { ceiling: saved, slowdown: Some(began) };
                self.delays.measure_from(acks.now + self.round_trip);
            }
            Phase::Slowed { .. } => {}
            Phase::Returning { ceiling, slowdown } => self.returning(acks, ceiling, slowdown),
            Phase::Probing | Phase::Steady => self.step(acks.now),
        }
    }

    /// Packets sent at `sent` were found lost at `now`: `persistent` when
    /// everything over a span of round trips was. Halved, as any
    /// congestion control does, once for each loss: what was sent before
    /// the last one is answered already. Nothing measured before it may be
    /// doubled back to.
    pub(super) fn lost(&mut self, now: Instant, sent: Instant, persistent: bool) {
        if sent <= self.recovering_from {
            return;
        }
        self.recovering_from = now;
        if let Phase::Slowed { .. } = self.phase {
            return;
        }
        self.bytes = if persistent { self.least() } else { (self.bytes / 2).max(self.least()) };
        self.held = self.bytes;
        if let Phase::Probing | Phase::Returning { .. } = self.phase {
            self.settle(now, None);
        }
        self.delays.measure_from(now + self.round_trip);
    }

    /// Doubling back to `ceiling` while the window is full, unless the
    /// queue passes the target first (the path became slower).
    fn returning(&mut self, acks: Acks, ceiling: u64, slowdown: Option<Instant>) {
        if self.delays.measured(acks.now, self.round_trip).is_some_and(|queued| queued > self.target) {
            self.settle(acks.now, slowdown);
            return self.step(acks.now);
        }
        if acks.limited {
            self.bytes = (self.bytes + acks.bytes).min(ceiling);
        }
        if self.bytes >= ceiling {
            self.settle(acks.now, slowdown);
            self.delays.measure_from(acks.now + self.round_trip * GROWN_MEASURED_AFTER / 4);
        }
    }

    /// Steady from `now`. After a slowdown that began at `slowdown` the
    /// next is set, as long after it as it lasted, times
    /// [`SLOWDOWN_SPACING`]; with none set yet, soon; else it stays.
    fn settle(&mut self, now: Instant, slowdown: Option<Instant>) {
        self.phase = Phase::Steady;
        self.next_slowdown = Some(match (slowdown, self.next_slowdown) {
            (Some(began), _) => now + now.saturating_duration_since(began) * SLOWDOWN_SPACING,
            (None, Some(next)) => next,
            (None, None) => now + self.round_trip * FIRST_SLOWDOWN_AFTER,
        });
    }

    /// Once a measurement is in: act on it, and measure again from a round
    /// trip on, when what is sent under the window as it is now comes
    /// back.
    fn step(&mut self, now: Instant) {
        let (Some(queued), Some(base)) = (self.delays.measured(now, self.round_trip), self.delays.base()) else {
            return;
        };
        self.delays.measure_from(now + self.round_trip);
        let limited = std::mem::take(&mut self.limited);
        let round_trip = base + queued;
        self.held = self.held.max(self.bytes - share(self.bytes, queued, round_trip));
        if let Phase::Probing = self.phase {
            return self.probe(now, queued, limited);
        }
        let over = queued > self.target;
        let cut_at = self.cut_at.take();
        if over && self.not_ours(queued, cut_at) {
            return self.measure_base_again(now);
        }
        if self.next_slowdown.is_some_and(|at| now >= at) {
            let saved = (self.bytes - share(self.bytes, queued, round_trip)).max(self.least());
            if !over {
                // What is held is measured afresh; over the target, the
                // queue is another flow's, and what was held before is
                // what to double back to once it goes.
                self.held = saved;
            }
            return self.slow_down(now, saved);
        }
        if over {
            self.empty = 0;
            self.cut_at = Some(queued);
            let excess = share(self.bytes, queued - self.target, round_trip).min(self.bytes / 2);
            return self.bytes = (self.bytes - excess).max(self.least());
        }
        if limited {
            self.grow(queued, round_trip);
        }
    }

    /// Probing: half the window more each measurement while it is full,
    /// measured once the queue it builds is all there, until the queue
    /// reads more than empty; above the target, the excess goes.
    fn probe(&mut self, now: Instant, queued: Duration, limited: bool) {
        let (part, whole) = EMPTY_BELOW;
        if queued >= self.target * part / whole {
            self.settle(now, None);
            self.empty = 0;
            if queued > self.target {
                let base = self.delays.base().unwrap_or_default();
                let excess = share(self.bytes, queued - self.target, base + queued).min(self.bytes / 2);
                self.bytes = (self.bytes - excess).max(self.least());
            }
            return;
        }
        if limited {
            self.bytes += self.bytes / 2;
            self.delays.measure_from(now + self.round_trip * GROWN_MEASURED_AFTER / 4);
        }
    }

    /// Below the target with the window full: half the room left, the
    /// share of the window the time to the target is, and at least the
    /// room's share of one packet so a small window with mild jitter
    /// doesn't stall. With the queue empty, the room is more than the
    /// delay tells: back to a window that queued nothing at once, or with
    /// none bigger, probing again.
    fn grow(&mut self, queued: Duration, round_trip: Duration) {
        let (part, whole) = EMPTY_BELOW;
        if queued >= self.target * part / whole {
            self.empty = 0;
            let room = self.target - queued;
            let proportional = share(self.bytes, room, round_trip) / 2;
            let additive = share(self.mtu, room, self.target);
            return self.bytes += proportional.max(additive);
        }
        self.empty += 1;
        if self.held > self.bytes {
            self.empty = 0;
            return self.phase = Phase::Returning { ceiling: self.held, slowdown: None };
        }
        if self.empty >= EMPTY_TO_PROBE {
            self.empty = 0;
            return self.phase = Phase::Probing;
        }
        self.bytes += share(self.bytes, self.target - queued, round_trip);
    }

    /// Whether a queue over the target isn't this connection's: the
    /// window is at its least, or a cut by the excess hardly shrank it.
    /// Another flow's queue stands, or the path grew longer.
    fn not_ours(&self, queued: Duration, cut_at: Option<Duration>) -> bool {
        let (part, whole) = NOT_OURS_ABOVE;
        let excess = |queue: Duration| queue.saturating_sub(self.target);
        let kept = cut_at.is_some_and(|before| excess(queued) > excess(before) * part / whole);
        self.bytes <= self.least() || (kept && queued > self.target * FAR_OVER)
    }

    /// The delay isn't this connection's: slow down to measure the base
    /// again. Two slowdowns in a row learn a longer path; either way the
    /// window held before is kept, to double back to once the queue reads
    /// empty (the other flow gone, or the longer path learned).
    fn measure_base_again(&mut self, now: Instant) {
        self.slow_down(now, self.least());
    }

    /// Hold the window at its least for two round trips, emptying this
    /// connection's own queue so the base is measured again; then double
    /// back to `saved`.
    fn slow_down(&mut self, now: Instant, saved: u64) {
        self.delays.new_cycle();
        let until = now + self.round_trip * SLOWDOWN_ROUND_TRIPS;
        self.phase = Phase::Slowed { began: now, until, saved };
        (self.bytes, self.empty) = (self.least(), 0);
        self.next_slowdown = None;
    }

    fn least(&self) -> u64 {
        LEAST_PACKETS * self.mtu
    }
}

/// The part of `window` that `part` of a round trip of `round_trip` is:
/// at the rate the window goes, the bytes that time carries.
fn share(window: u64, part: Duration, round_trip: Duration) -> u64 {
    (u128::from(window) * part.as_nanos() / round_trip.as_nanos().max(1)) as u64
}
