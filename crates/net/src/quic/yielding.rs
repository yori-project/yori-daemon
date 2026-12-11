//! The congestion control of a forward connection: it **yields**. A
//! forward never slows a terminal's traffic (gate M8f, Q4), and even on a
//! connection of its own it would: a bulk flow fills the buffer of the
//! path's bottleneck (a hotel's Wi-Fi, a phone's uplink, a relay's link),
//! and a keystroke's echo waits behind it. So this controller measures
//! the queueing delay it adds and keeps it at a small [`YIELDING_TARGET`],
//! taking only what the path has spare.
//!
//! It is delay-based, in the shape of the IETF's LEDBAT++, built from the
//! published descriptions:
//!
//! - **Delay from round trips** ([`delays`]). The base is the least round
//!   trip of the last two slowdown cycles. A measurement is the least
//!   round trip from a moment on, over a quarter round trip and 32
//!   samples, or a whole round trip when fewer come, so noise, which only
//!   adds, isn't taken for a queue. Less the base, it is the queue.
//! - **Every decision on a fresh measurement.** After each change of the
//!   window the next measurement starts a round trip on, when what is
//!   sent under the new window comes back, and after a growth of more
//!   than a step, once the queue it builds is all there: no decision acts
//!   on a queue an older window built. On a path of a millisecond a round
//!   trip is far shorter than 32 samples take, and deciding on samples
//!   that old grew the window past the buffer.
//! - **Probing**, from the start and whenever the queue reads empty twice
//!   with no bigger window known: half the window more each measurement
//!   while it is full, until the queue reads a quarter of the target;
//!   then what is over the target goes.
//! - **Steady**, toward the target: above it, the window loses the excess
//!   queue's share of it (at most half); under it and full, it gains half
//!   the room left's share; with the queue empty, it goes back at once to
//!   the biggest window measured to queue nothing (another flow that
//!   shared the path left), or gains all the room. LEDBAT++ scales its
//!   decrease by the target, which with a target far below the round trip
//!   empties the queue, and the link, at every step; this scales by the
//!   round trip, removing exactly the excess.
//! - **A queue not its own.** With the window at its least, or a cut by
//!   the excess leaving most of a queue over twice the target, the queue
//!   is another flow's or the path grew longer: it slows down to measure
//!   the base again, keeping the window it knew to go back to once the
//!   queue reads empty. Two in a row learn a longer path.
//! - **Slowdowns.** Two round trips after probing ends, and then 19 times
//!   as long after each as it lasted (LEDBAT++ waits 9 times, which cost
//!   a lone forward a tenth of the link), the window is held at two
//!   packets for two round trips, emptying the connection's own queue so
//!   the base is measured again, then doubles back to the window that
//!   queued nothing.
//! - **Loss** halves the window, once for each loss, as every congestion
//!   control does (a lost keystroke costs its echo far more than a
//!   queue), and forgets the window it knew.
//!
//! [`Yields`] builds one for each connection that uses it. quinn calls
//! every method from the connection's own task: the acknowledgements of
//! one ACK frame one by one, then the end of them, with at most a change
//! of packet size among them (a size probe acknowledged).

mod delays;
mod window;

use std::sync::Arc;
use std::time::{Duration, Instant};
use window::{Acks, Window};

/// The queueing delay a forward connection holds itself to: the most it
/// adds to a keystroke's echo, beyond what a probe overshoots by for a
/// measurement. The smallest that still carries a forward at least 90%
/// as fast as an ordinary connection on a 20 Mbit/s path with a 60 ms
/// round trip (gate M8f, Open during build row 1, which records what was
/// measured).
pub const YIELDING_TARGET: Duration = Duration::from_millis(5);

/// Builds a forward connection's congestion controller: the one that
/// yields ([`YIELDING_TARGET`]). A forward connection's transport takes
/// it at both ends through [`Yields::onto`], which also asks the other end
/// for what it needs: an acknowledgement of every packet at once.
#[derive(Clone, Copy, Debug)]
pub struct Yields {
    target: Duration,
}

impl Default for Yields {
    fn default() -> Yields {
        Yields { target: YIELDING_TARGET }
    }
}

impl Yields {
    /// Tests: one holding the queue at `target` in place of [`YIELDING_TARGET`],
    /// to measure what each target costs.
    #[cfg(feature = "test-hooks")]
    pub fn aiming_at(target: Duration) -> Yields {
        Yields { target }
    }

    /// Make `transport` yield: its congestion controllers this one's, and
    /// the other end asked (QUIC's acknowledgement frequency, which quinn
    /// speaks at both ends) to acknowledge every packet as it comes. By
    /// default an end waits up to 25 ms for a second packet before it
    /// acknowledges the first, which a round trip measured then counts.
    /// Whether that still needs asking is open (gate M8f, Open during
    /// build row 2): a measurement's least sample passes over it. It
    /// costs the other way an acknowledgement for each packet rather than
    /// each second one: some 2% of the bytes that come. Both ends of a
    /// forward connection send, so both take it.
    pub fn onto(self, transport: &mut quinn::TransportConfig) {
        let mut acknowledging = quinn::AckFrequencyConfig::default();
        acknowledging.ack_eliciting_threshold(quinn::VarInt::from_u32(0));
        transport.congestion_controller_factory(Arc::new(self)).ack_frequency_config(Some(acknowledging));
    }
}

impl quinn::congestion::ControllerFactory for Yields {
    fn build(self: Arc<Self>, now: Instant, current_mtu: u16) -> Box<dyn quinn::congestion::Controller> {
        Box::new(Yielding::new(self.target, now, current_mtu))
    }
}

/// A connection's yielding congestion controller ([`Yields`]).
#[derive(Clone, Debug)]
struct Yielding {
    window: Window,
    /// The acknowledgements of the ACK frame being read.
    batch: Batch,
}

impl Yielding {
    fn new(target: Duration, now: Instant, mtu: u16) -> Yielding {
        Yielding { window: Window::new(target, now, mtu), batch: Batch::default() }
    }

    /// A packet of `bytes` sent at `sent` was acknowledged at `now`, the
    /// connection's smoothed round trip being `smoothed`: quinn's
    /// `on_ack`, apart from its round trip estimator, which only quinn
    /// makes.
    fn acknowledged(&mut self, now: Instant, sent: Instant, bytes: u64, app_limited: bool, smoothed: Duration) {
        let batch = &mut self.batch;
        let took = now.saturating_duration_since(sent);
        batch.bytes += bytes;
        batch.rtt = Some(batch.rtt.map_or(took, |least| least.min(took)));
        batch.limited |= !app_limited;
        batch.smoothed = smoothed;
    }
}

/// What the acknowledgements of one ACK frame said so far.
#[derive(Clone, Copy, Debug, Default)]
struct Batch {
    bytes: u64,
    rtt: Option<Duration>,
    limited: bool,
    smoothed: Duration,
}

impl quinn::congestion::Controller for Yielding {
    fn on_ack(&mut self, now: Instant, sent: Instant, bytes: u64, app_limited: bool, rtt: &quinn_proto::RttEstimator) {
        self.acknowledged(now, sent, bytes, app_limited, rtt.get());
    }

    fn on_end_acks(&mut self, now: Instant, _in_flight: u64, _app_limited: bool, _largest: Option<u64>) {
        let Batch { bytes, rtt, limited, smoothed } = std::mem::take(&mut self.batch);
        if bytes > 0 {
            self.window.acked(Acks { now, bytes, rtt, limited, smoothed });
        }
    }

    fn on_congestion_event(&mut self, now: Instant, sent: Instant, persistent: bool, _lost_bytes: u64) {
        self.window.lost(now, sent, persistent);
    }

    fn on_mtu_update(&mut self, new_mtu: u16) {
        self.window.mtu_is(new_mtu);
    }

    fn window(&self) -> u64 {
        self.window.bytes()
    }

    fn clone_box(&self) -> Box<dyn quinn::congestion::Controller> {
        Box::new(self.clone())
    }

    fn initial_window(&self) -> u64 {
        self.window.initial()
    }

    fn into_any(self: Box<Self>) -> Box<dyn std::any::Any> {
        self
    }
}

#[cfg(test)]
mod bottleneck;
#[cfg(test)]
mod tests;
