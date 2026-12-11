//! The congestion control of a forward connection: it **yields**. A
//! forward never slows a terminal's traffic (gate M8f, Q4), and even on a
//! connection of its own it would: a bulk flow fills the buffer of the
//! path's bottleneck (a hotel's Wi-Fi, a phone's uplink, a relay's link),
//! and a keystroke's echo waits behind it. So this controller measures
//! the queueing delay it adds and keeps it at a small [`YIELDING_TARGET`], taking
//! only what the path has spare.
//!
//! It is delay-based, in the shape of the IETF's LEDBAT++, built from the
//! published descriptions:
//!
//! - **Delay from round trips.** The base is the least round trip of the
//!   last two slowdown cycles; the round trip now is the least of the
//!   last quarter round trip, and of the last 32 samples when they span
//!   longer, so noise, which only adds, isn't taken for a queue
//!   ([`delays`]). Their difference is the queueing delay.
//! - **Once a round trip, toward the target.** Above it the window loses
//!   all of the excess at once, so the queue is back at the target a
//!   round trip later; below it the window grows by half the room left
//!   and at least a packet, while it is full. LEDBAT++ scales its
//!   decrease by the target, which with a target far below the round
//!   trip empties the queue, and the link, at every step; this scales by
//!   the round trip, removing exactly the excess.
//! - **Slow start** ends once the queue passes three quarters of the
//!   target.
//! - **Slowdowns.** Two round trips after the first slow start, and then
//!   19 times as long after each as it lasted (LEDBAT++ waits 9 times,
//!   which cost a lone forward a tenth of the link), the window is held
//!   at two packets for two round trips, emptying the connection's own
//!   queue so the base is measured again, then doubles back to the
//!   window that queued nothing.
//! - **Loss** halves the window, once for each loss, as every congestion
//!   control does: a lost keystroke costs its echo far more than a queue.
//!
//! [`Yields`] builds one for each connection that uses it. quinn calls
//! every method from the connection's own task, and never between the
//! acknowledgements of one ACK frame and the end of them.

mod delays;
mod window;

use std::sync::Arc;
use std::time::{Duration, Instant};
use window::{Acks, Window};

/// The queueing delay a forward connection holds itself to: the most it
/// adds to a keystroke's echo, beyond what a slow start overshoots by for
/// a round trip. The smallest that still carries a forward at least 90%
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
    /// acknowledges the first, and once the window is small every packet
    /// waits for that: each round trip measured was up to 25 ms long, the
    /// window shrank for the queue that seemed to be, and the forward
    /// crawled at a tenth of a megabit on an empty 20 Mbit/s path. It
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
        Box::new(Yielding { window: Window::new(self.target, now, current_mtu), batch: Batch::default() })
    }
}

/// A connection's yielding congestion controller ([`Yields`]).
#[derive(Clone, Debug)]
struct Yielding {
    window: Window,
    /// The acknowledgements of the ACK frame being read.
    batch: Batch,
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
        let batch = &mut self.batch;
        let took = now.saturating_duration_since(sent);
        batch.bytes += bytes;
        batch.rtt = Some(batch.rtt.map_or(took, |least| least.min(took)));
        batch.limited |= !app_limited;
        batch.smoothed = rtt.get();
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
mod tests;
