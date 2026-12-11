//! The decisions of a yielding controller, apart from quinn: how big its
//! window is after each batch of acknowledgements and each loss.

use super::delays::Delays;
use std::time::{Duration, Instant};

/// The least window, in packets: what a slowdown holds it at, and what
/// it never goes below.
const LEAST_PACKETS: u64 = 2;

/// The window a connection starts with, in packets, as quinn's own
/// controllers do.
const INITIAL_PACKETS: u64 = 10;

/// The connection's first slow start ends once the queue it adds passes
/// this part of the target: the queue shows a round trip late, so it
/// stops short of the target, and the excess it overshot by is drained
/// next.
const STARTING_ENDS_AT: (u32, u32) = (3, 4);

/// How long a slowdown holds the window at its least, in round trips:
/// one for what was in flight to arrive, one for what is sent then to
/// come back with the base.
const SLOWDOWN_ROUND_TRIPS: u32 = 2;

/// How long after the first slow start ends the first slowdown comes, in
/// round trips: soon, so a base measured while another flow's queue
/// stood is measured again.
const FIRST_SLOWDOWN_AFTER: u32 = 2;

/// How much longer than a slowdown lasted the next one waits: slowed a
/// twentieth of the time at most. LEDBAT++ waits nine times as long, but
/// a slowdown costs about three quarters of the link while it lasts, and
/// a forward is to carry at least nine tenths of what an ordinary
/// connection does (gate M8f, Q5); a longer path is still learned within
/// two of them ([`Delays`]).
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
    /// When the window may next move for the delay: once a round trip, so
    /// each move is seen in the delay before the next.
    next_step: Instant,
    /// Whether any acknowledgement since the last step came with the
    /// window full.
    limited: bool,
    /// When the next slowdown begins.
    next_slowdown: Option<Instant>,
}

#[derive(Clone, Copy, Debug)]
enum Phase {
    /// Growing by what is acknowledged until the queue shows, or up to
    /// `ceiling`. `slowdown`: when the slowdown this ends began.
    Starting { ceiling: Option<u64>, slowdown: Option<Instant> },
    /// Holding the queue at the target.
    Steady,
    /// Held at the least window until `until`, then starting again up to
    /// `saved`.
    Slowed { began: Instant, until: Instant, saved: u64 },
}

impl Window {
    pub(super) fn new(target: Duration, now: Instant, mtu: u16) -> Window {
        let mtu = u64::from(mtu);
        Window {
            target,
            mtu,
            bytes: INITIAL_PACKETS * mtu,
            phase: Phase::Starting { ceiling: None, slowdown: None },
            delays: Delays::default(),
            round_trip: Duration::ZERO,
            recovering_from: now,
            next_step: now,
            limited: false,
            next_slowdown: None,
        }
    }

    /// Tests: a window of `bytes` held steady at `now` on a path whose
    /// base is `base`, the round trip smoothed to it too, its next
    /// slowdown a minute off.
    #[cfg(test)]
    pub(super) fn held_steady(target: Duration, now: Instant, mtu: u16, bytes: u64, base: Duration) -> Window {
        let mut window = Window::new(target, now, mtu);
        window.delays.sample(now, base, base);
        window.round_trip = base;
        (window.bytes, window.phase) = (bytes, Phase::Steady);
        window.next_slowdown = Some(now + Duration::from_secs(60));
        window
    }

    /// Tests: the round trip now measured as `rtt` at `now`, every sample
    /// before it forgotten, with nothing decided on it yet: `now` a
    /// quarter round trip after the samples before it.
    #[cfg(test)]
    pub(super) fn measured(&mut self, now: Instant, rtt: Duration) {
        for _ in 0..=super::delays::RECENT_FEWEST {
            self.delays.sample(now, rtt, self.round_trip);
        }
    }

    /// How many bytes may be in flight.
    pub(super) fn bytes(&self) -> u64 {
        self.bytes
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
        self.round_trip = acks.smoothed;
        if let Some(rtt) = acks.rtt {
            self.delays.sample(acks.now, rtt, acks.smoothed);
        }
        self.limited |= acks.limited;
        match self.phase {
            Phase::Slowed { began, until, saved } if acks.now >= until => {
                self.phase = Phase::Starting { ceiling: Some(saved), slowdown: Some(began) };
            }
            Phase::Slowed { .. } => {}
            Phase::Starting { ceiling, slowdown } => self.start(acks, ceiling, slowdown),
            Phase::Steady => self.steady(acks.now),
        }
    }

    /// Packets sent at `sent` were found lost at `now`: `persistent` when
    /// everything over a span of round trips was. Halved, as any
    /// congestion control does, once for each loss: what was sent before
    /// the last one is answered already.
    pub(super) fn lost(&mut self, now: Instant, sent: Instant, persistent: bool) {
        if sent <= self.recovering_from {
            return;
        }
        self.recovering_from = now;
        if let Phase::Slowed { .. } = self.phase {
            return;
        }
        self.bytes = if persistent { self.least() } else { (self.bytes / 2).max(self.least()) };
        if let Phase::Starting { slowdown, .. } = self.phase {
            self.settle(now, slowdown);
        }
        self.next_step = now + self.round_trip;
    }

    /// Slow start: while the window is full it grows by what is
    /// acknowledged, doubling each round trip, back up to a ceiling the
    /// path carried before a slowdown, stopping short of it only once the
    /// queue passes the target. With no ceiling known (the connection's
    /// first) it grows by half as much, so what it overshoots the path by
    /// in the round trip the queue takes to show is half as much, and
    /// stops as the queue nears the target ([`STARTING_ENDS_AT`]). A ramp
    /// back stopped that early, by a busy machine's noise, would climb
    /// the rest at the steady steps' pace, a packet or two a round trip.
    fn start(&mut self, acks: Acks, ceiling: Option<u64>, slowdown: Option<Instant>) {
        let (part, whole) = STARTING_ENDS_AT;
        let ends_at = if ceiling.is_some() { self.target } else { self.target * part / whole };
        if self.delays.queueing().is_some_and(|queued| queued > ends_at) {
            self.settle(acks.now, slowdown);
            return self.steady(acks.now);
        }
        if !acks.limited {
            return;
        }
        let grown = self.bytes + if ceiling.is_some() { acks.bytes } else { acks.bytes / 2 };
        match ceiling {
            Some(ceiling) if grown >= ceiling => {
                self.bytes = ceiling;
                self.settle(acks.now, slowdown);
            }
            _ => self.bytes = grown,
        }
    }

    /// A slow start ended at `now`: steady from here, and the next
    /// slowdown set, as long after the one that ended as it lasted, times
    /// [`SLOWDOWN_SPACING`], or soon after the first slow start.
    fn settle(&mut self, now: Instant, slowdown: Option<Instant>) {
        self.phase = Phase::Steady;
        self.next_step = now;
        self.next_slowdown = Some(match slowdown {
            Some(began) => now + now.saturating_duration_since(began) * SLOWDOWN_SPACING,
            None => now + self.round_trip * FIRST_SLOWDOWN_AFTER,
        });
    }

    /// Once a round trip: move the window toward the one that queues the
    /// target, given the round trip now. Above the target, by all of the
    /// excess at once (at most half the window); below it, by half the
    /// room left, and at least a packet, while the window is full.
    fn steady(&mut self, now: Instant) {
        if self.next_slowdown.is_some_and(|at| now >= at) {
            return self.slow_down(now);
        }
        if now < self.next_step {
            return;
        }
        let (Some(queued), Some(base)) = (self.delays.queueing(), self.delays.base()) else { return };
        self.next_step = now + self.round_trip;
        let limited = std::mem::take(&mut self.limited);
        let round_trip = base + queued;
        if queued > self.target {
            self.bytes -= share(self.bytes, queued - self.target, round_trip).min(self.bytes / 2);
        } else if limited {
            self.bytes += (share(self.bytes, self.target - queued, round_trip) / 2).max(self.mtu);
        }
        self.bytes = self.bytes.max(self.least());
    }

    /// Hold the window at its least for a while, emptying this
    /// connection's own queue so the base is measured again. What it
    /// doubles back to after is the window that queued nothing: the one
    /// now, less its share of the queue. Doubling all the way back to the
    /// window that queued the target put that queue up at twice the rate
    /// in the last round trip of it, every slowdown; the steady steps
    /// climb the rest.
    fn slow_down(&mut self, now: Instant) {
        let saved = match (self.delays.base(), self.delays.queueing()) {
            (Some(base), Some(queued)) => self.bytes - share(self.bytes, queued, base + queued),
            _ => self.bytes,
        };
        self.delays.new_cycle();
        let until = now + self.round_trip * SLOWDOWN_ROUND_TRIPS;
        self.phase = Phase::Slowed { began: now, until, saved: saved.max(self.least()) };
        self.bytes = self.least();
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
