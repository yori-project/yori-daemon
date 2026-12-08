//! Noticing that the relay stopped answering: what a connection has sent
//! and heard, and the round trip of its `Ping`s, decide when it asks the relay
//! with a `Ping` at once and when it tells its holder the relay isn't
//! answering. A NAT that rebinds the machine's mapping, or a relay that drops
//! its new source, changes nothing the machine can see: only the relay's
//! silence says it.
//!
//! This only decides; the connection's reader does what it says, at the
//! times it gives ([`Answering::due`]).

use std::collections::VecDeque;
use std::time::Duration;
use tokio::time::Instant;

/// The most `Ping`s kept waiting for their `Pong`: past it the oldest is
/// forgotten, and gives no round trip.
const PINGS_KEPT: usize = 8;

/// What a connection has sent and heard, as the relay's answering goes.
#[derive(Clone, Debug)]
pub(super) struct Answering {
    /// `relay_ask_after`: sent and heard nothing since for this long, a
    /// `Ping` goes now.
    ask_after: Duration,
    /// `relay_answer_wait`: the least wait for an answer.
    floor: Duration,
    round_trip: Option<RoundTrip>,
    /// When each `Ping` waiting for its `Pong` went, oldest first.
    pings: VecDeque<Instant>,
    /// When the relay was last heard.
    last_heard: Instant,
    /// The first time the holder sent anything since the relay was last
    /// heard.
    sent: Option<Instant>,
    /// The first `Ping` since the relay was last heard.
    asked: Option<Instant>,
    /// The holder has been told the relay isn't answering, and nothing
    /// has been heard since.
    said: bool,
    /// No word is said before this: the answer wait after a take-over
    /// was proved.
    quiet_until: Option<Instant>,
}

/// What is due at the time [`Answering::due`] gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Due {
    /// Send a `Ping` now.
    Ask,
    /// Tell the holder the relay isn't answering.
    Unanswered,
}

impl Answering {
    pub(super) fn new(timers: &yori_proto::timers::Table) -> Answering {
        Answering {
            ask_after: timers.relay_ask_after,
            floor: timers.relay_answer_wait,
            round_trip: None,
            pings: VecDeque::new(),
            last_heard: Instant::now(),
            sent: None,
            asked: None,
            said: false,
            quiet_until: None,
        }
    }

    /// The relay was heard at `now`: a frame or a packet.
    pub(super) fn heard(&mut self, now: Instant) {
        (self.sent, self.asked, self.said, self.last_heard) = (None, None, false, now);
    }

    /// When the relay was last heard.
    pub(super) fn last_heard(&self) -> Instant {
        self.last_heard
    }

    /// The relay answered a `Ping` at `now`.
    pub(super) fn ponged(&mut self, now: Instant) {
        self.heard(now);
        if let Some(pinged) = self.pings.pop_front() {
            let sample = now.saturating_duration_since(pinged);
            self.round_trip = Some(self.round_trip.map_or_else(|| RoundTrip::first(sample), |rt| rt.next(sample)));
        }
    }

    /// The holder sent something at `now`. `true` when it is the first
    /// since the relay was last heard: the time anything is due changed.
    pub(super) fn sent(&mut self, now: Instant) -> bool {
        let first = self.sent.is_none();
        self.sent.get_or_insert(now);
        first
    }

    /// A `Ping` went at `now`.
    pub(super) fn pinged(&mut self, now: Instant) {
        if self.pings.len() == PINGS_KEPT {
            self.pings.pop_front();
        }
        self.pings.push_back(now);
        self.asked.get_or_insert(now);
    }

    /// A take-over was proved at `now`: the connection reaches the relay
    /// on a new transport connection, which nothing was asked on yet, and
    /// no word is said for the answer wait.
    pub(super) fn proved(&mut self, now: Instant) {
        self.pings.clear();
        self.heard(now);
        self.quiet_until = Some(now + self.answer_wait());
    }

    /// How long a `Ping` with nothing heard after it waits before the
    /// relay counts as not answering: the floor, or three probe timeouts
    /// of the measured round trip when that is longer.
    pub(super) fn answer_wait(&self) -> Duration {
        let measured = self.round_trip.map_or(Duration::ZERO, |rt| rt.probe_timeout() * 3);
        measured.max(self.floor)
    }

    /// What is due next, and when: nothing while nothing is.
    pub(super) fn due(&self) -> Option<(Instant, Due)> {
        if let Some(asked) = self.asked {
            if self.said {
                return None;
            }
            let at = (asked + self.answer_wait()).max(self.quiet_until.unwrap_or(asked));
            return Some((at, Due::Unanswered));
        }
        self.sent.map(|sent| (sent + self.ask_after, Due::Ask))
    }

    /// What to do at `now`, a take-over being under way or not: nothing
    /// before it is due, and no word while a take-over is under way (a
    /// socket closed under a `Ping` leaves it unanswered, and that is the
    /// take-over already running).
    pub(super) fn act(&mut self, now: Instant, under_way: bool) -> Option<Due> {
        let (at, due) = self.due()?;
        if now < at || (due == Due::Unanswered && under_way) {
            return None;
        }
        if due == Due::Unanswered {
            self.said = true;
        }
        Some(due)
    }
}

/// A smoothed round trip and its variation, from `Ping` to `Pong` (RFC
/// 6298's estimator; the same over UDP and TCP).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RoundTrip {
    smoothed: Duration,
    variation: Duration,
}

impl RoundTrip {
    fn first(sample: Duration) -> RoundTrip {
        RoundTrip { smoothed: sample, variation: sample / 2 }
    }

    fn next(self, sample: Duration) -> RoundTrip {
        let off = self.smoothed.abs_diff(sample);
        RoundTrip { smoothed: (self.smoothed * 7 + sample) / 8, variation: (self.variation * 3 + off) / 4 }
    }

    /// The smoothed round trip plus four times its variation.
    fn probe_timeout(self) -> Duration {
        self.smoothed + self.variation * 4
    }
}

#[cfg(test)]
mod tests;
