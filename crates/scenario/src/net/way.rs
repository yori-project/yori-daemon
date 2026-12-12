//! One way of a link: its conditions, and the datagrams it holds until
//! each falls due, past its bottleneck where it has a rate.

use super::seed::Rng;
use super::{Counts, Out, QUEUE_BYTES, QUEUE_DATAGRAMS};
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::time::Instant;

/// What an IPv4 and a UDP header add to each datagram on the wire, which
/// a way's rate counts.
const HEADERS: u64 = 28;

#[derive(Clone, Copy, Default)]
pub(super) struct Conditions {
    pub(super) latency: Duration,
    pub(super) jitter: Duration,
    /// The chance of losing a datagram, 0 to 1.
    pub(super) loss: f64,
    pub(super) cut: bool,
    /// The most bits a second it passes, its bottleneck's rate; with none,
    /// each goes as it comes.
    pub(super) rate: Option<u64>,
}

pub(super) struct Way {
    pub(super) conditions: Conditions,
    pub(super) losing: Rng,
    pub(super) jittering: Rng,
    pub(super) queue: VecDeque<Queued>,
    pub(super) bytes: usize,
    /// When the last datagram queued falls due: none may come before it.
    last_due: Option<Instant>,
    /// When its bottleneck has passed every datagram it took, on a way
    /// with a rate.
    passed_at: Option<Instant>,
    pub(super) counts: Counts,
}

pub(super) struct Queued {
    pub(super) due: Instant,
    /// A refusal instead of a datagram: the end that sends on this way
    /// answered "port unreachable" from `to`. Nothing of `out` and
    /// `bytes` is sent for one.
    pub(super) refusal: bool,
    pub(super) out: Out,
    pub(super) to: SocketAddr,
    pub(super) bytes: Vec<u8>,
}

impl Way {
    pub(super) fn new(losing: Rng, jittering: Rng) -> Way {
        Way {
            conditions: Conditions::default(),
            losing,
            jittering,
            queue: VecDeque::new(),
            bytes: 0,
            last_due: None,
            passed_at: None,
            counts: Counts::default(),
        }
    }

    /// Whether its queue has room for `len` bytes more, in one datagram.
    pub(super) fn has_room(&self, len: usize) -> bool {
        self.queue.len() < QUEUE_DATAGRAMS && self.bytes + len <= QUEUE_BYTES
    }

    /// Queue what arrived `now`, `jitter` drawn for it: due once its
    /// bottleneck has passed it, after everything it took before (on a
    /// way with a rate), and its latency and jitter have gone by; never
    /// before the one ahead of it.
    pub(super) fn push(&mut self, now: Instant, jitter: Duration, queued: Arriving) {
        let c = self.conditions;
        let passed = match c.rate {
            Some(rate) => {
                let passed = self.passed_at.map_or(now, |at| at.max(now)) + crossing(queued.bytes.len(), rate);
                self.passed_at = Some(passed);
                passed
            }
            None => now,
        };
        let due = self.last_due.map_or(passed + c.latency + jitter, |last| last.max(passed + c.latency + jitter));
        self.last_due = Some(due);
        self.bytes += queued.bytes.len();
        let Arriving { refusal, out, to, bytes } = queued;
        self.queue.push_back(Queued { due, refusal, out, to, bytes });
    }

    /// How long a datagram arriving `now` waits at its bottleneck for
    /// what is ahead of it there: none on a way with no rate.
    pub(super) fn waits_at_its_bottleneck(&self, now: Instant) -> Duration {
        self.passed_at.map_or(Duration::ZERO, |at| at.saturating_duration_since(now))
    }
}

/// What arrives to be queued on a way ([`Way::push`]).
pub(super) struct Arriving {
    pub(super) refusal: bool,
    pub(super) out: Out,
    pub(super) to: SocketAddr,
    pub(super) bytes: Vec<u8>,
}

/// How long `len` bytes and their headers take to pass a bottleneck of
/// `rate` bits a second.
fn crossing(len: usize, rate: u64) -> Duration {
    Duration::from_secs_f64((len as u64 + HEADERS) as f64 * 8.0 / rate as f64)
}
