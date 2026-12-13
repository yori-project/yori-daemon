//! A path simulated packet by packet, for the yielding controller's
//! tests: a bottleneck of a rate with a drop-tail buffer, a base round
//! trip, a forward sending under the controller's quinn adapter
//! ([`Yielding`]), fed as quinn feeds it (each acknowledgement of an ACK
//! frame, then the end of them; each loss), and what a keystroke arriving
//! at the bottleneck would wait. On top: noise on every acknowledgement,
//! random loss after the bottleneck, an ACK frame for every packet or for
//! every second one (25 ms for a lone one), a competing flow under an
//! ordinary window (Reno's), and a route that changes.
//!
//! It paces each flow as quinn does: a window's packets at five quarters
//! of the window a round trip, in bursts of a millisecond's worth (10 to
//! 256 packets). What it leaves out of quinn: its loss detection (a packet is
//! found lost three packet times after it would have been acknowledged,
//! and persistent congestion never), and its round trip estimator (the
//! smoothed round trip here is RFC 9002's average of each frame's newest
//! sample). Time is simulated: no machine's load is in it.

mod flow_window;

use flow_window::FlowWindow;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::time::{Duration, Instant};

const MTU: u16 = 1200;
const PACKET: u64 = MTU as u64;

/// How often a keystroke is typed: what its wait is sampled at.
const KEYSTROKE_EVERY: Duration = Duration::from_millis(20);

/// How long an end waits to acknowledge a lone packet when it
/// acknowledges every second one.
const ACK_DELAY: Duration = Duration::from_millis(25);

/// The fewest and the most packets a flow sends in a burst, and what it
/// sends them at: quinn's pacer's.
const BURST_PACKETS: (f64, f64) = (10.0, 256.0);
const PACING_RATE: f64 = 1.25;

/// A path, and what runs on it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Path {
    pub(super) bits_per_second: u64,
    pub(super) base: Duration,
    /// The longest the bottleneck's buffer holds a packet.
    pub(super) buffer: Duration,
    /// The mean of the noise added to each acknowledgement's round trip,
    /// drawn from an exponential distribution: a busy machine's
    /// scheduling, a radio's retries.
    pub(super) noise: Duration,
    pub(super) lost_per_million: u64,
    /// An ACK frame for every this many packets.
    pub(super) acked_every: usize,
    /// From when the base becomes another.
    pub(super) route_change: Option<(Duration, Duration)>,
    /// When a flow under an ordinary window shares the bottleneck.
    pub(super) competing: Option<(Duration, Duration)>,
    pub(super) seconds: u64,
}

impl Path {
    /// 20 Mbit/s, a 60 ms round trip, a 200 ms buffer, every packet
    /// acknowledged at once, for 30 s.
    pub(super) const HOTEL: Path = Path {
        bits_per_second: 20_000_000,
        base: Duration::from_millis(60),
        buffer: Duration::from_millis(200),
        noise: Duration::ZERO,
        lost_per_million: 0,
        acked_every: 1,
        route_change: None,
        competing: None,
        seconds: 30,
    };
}

/// What a forward did on a [`Path`].
#[derive(Debug)]
pub(super) struct Run {
    /// What it carried, as a share of what the bottleneck could.
    pub(super) carried: f64,
    /// What the competing flow carried, the same way.
    pub(super) competing_carried: f64,
    /// What a keystroke typed every 20 ms would have waited at the
    /// bottleneck, sorted.
    pub(super) waits: Vec<Duration>,
    /// What it carried each second, as a share of the bottleneck.
    pub(super) each_second: Vec<f64>,
}

impl Run {
    /// The wait of a keystroke at the `percent`th percentile.
    pub(super) fn wait(&self, percent: usize) -> Duration {
        self.waits[(self.waits.len() - 1) * percent / 100]
    }
}

/// What a flow sends under.
#[derive(Clone, Copy, Debug)]
pub(super) enum Sender {
    /// The yielding controller, aiming at a target.
    Yielding(Duration),
    /// An ordinary window (Reno's): a plain connection, to judge by.
    Ordinary,
}

impl std::fmt::Display for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let percent = |share: f64| format!("{:.0}", share * 100.0);
        let seconds: Vec<String> = self.each_second.iter().map(|&share| percent(share)).collect();
        write!(
            f,
            "carried {:.1}% (beside it {:.1}%), a keystroke waits p50 {:.2?} p99 {:.2?}; each second, %: {}",
            self.carried * 100.0,
            self.competing_carried * 100.0,
            self.wait(50),
            self.wait(99),
            seconds.join(" "),
        )
    }
}

/// A forward sending under `sender` on `path`, from its first packet.
pub(super) fn run(path: Path, sender: Sender) -> Run {
    let start = Instant::now();
    let mut world = World::new(path, sender, start);
    let end = start + Duration::from_secs(path.seconds);
    while let Some(Reverse((at, event))) = world.events.pop() {
        if at >= end {
            break;
        }
        world.type_until(at);
        world.happen(at, event);
        world.send(at);
    }
    world.finish()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Event {
    /// A packet of `flow` sent at `sent` reached the other end.
    Arrived { flow: usize, sent: Instant },
    /// The other end's wait to acknowledge a lone packet of `flow` ended.
    AckDue { flow: usize, frame: u64 },
    /// An ACK frame of `flow`, its `frame`th, came back.
    Acked { flow: usize, frame: u64 },
    /// `flow` found its packet sent at `sent` lost.
    Lost { flow: usize, sent: Instant },
    /// The competing flow starts or stops.
    Competing,
    /// `flow`'s pacer lets it send again.
    Paced { flow: usize },
}

struct World {
    path: Path,
    start: Instant,
    flows: Vec<Flow>,
    events: BinaryHeap<Reverse<(Instant, Event)>>,
    /// When the bottleneck is free again.
    free: Instant,
    sending: Duration,
    next_keystroke: Instant,
    waits: Vec<Duration>,
    random: u64,
}

struct Flow {
    window: FlowWindow,
    in_flight: u64,
    smoothed: Option<Duration>,
    delivered: u64,
    each_second: Vec<u64>,
    active: bool,
    /// Packets arrived, not yet acknowledged.
    unacked: Vec<Instant>,
    /// ACK frames on their way back, by number.
    frames: Vec<Vec<Instant>>,
    /// When the last ACK frame came back: they come in order.
    last_acked: Instant,
    /// Packets the pacer lets go now, and when it was last filled.
    tokens: f64,
    filled: Instant,
    /// When the pacer next lets it send, if it waits for it.
    paced: Option<Instant>,
}

impl World {
    fn new(path: Path, sender: Sender, start: Instant) -> World {
        let flow = |window, active| Flow {
            window,
            in_flight: 0,
            smoothed: None,
            delivered: 0,
            each_second: vec![0; path.seconds as usize + 1],
            active,
            unacked: Vec::new(),
            frames: Vec::new(),
            last_acked: start,
            tokens: BURST_PACKETS.0,
            filled: start,
            paced: None,
        };
        let reno = || FlowWindow::ordinary(start);
        let forward = match sender {
            Sender::Yielding(target) => FlowWindow::yielding(target, start),
            Sender::Ordinary => reno(),
        };
        let mut flows = vec![flow(forward, true)];
        let mut events = BinaryHeap::new();
        if let Some((from, until)) = path.competing {
            flows.push(flow(reno(), false));
            events.push(Reverse((start + from, Event::Competing)));
            events.push(Reverse((start + until, Event::Competing)));
        }
        let sending = Duration::from_nanos(PACKET * 8 * 1_000_000_000 / path.bits_per_second);
        let mut world = World {
            path,
            start,
            flows,
            events,
            free: start,
            sending,
            next_keystroke: start,
            waits: Vec::new(),
            random: 0x9e37_79b9_7f4a_7c15,
        };
        world.send(start);
        world
    }

    /// Every flow sends what its window and its pacer allow at `now`.
    fn send(&mut self, now: Instant) {
        for flow in 0..self.flows.len() {
            let rate = self.fill(flow, now);
            while self.flows[flow].active && self.flows[flow].in_flight + PACKET <= self.flows[flow].window.bytes() {
                if self.flows[flow].tokens < 1.0 {
                    let wait = Duration::from_secs_f64((1.0 - self.flows[flow].tokens) / rate);
                    let wakes = now + wait.max(Duration::from_micros(1));
                    if self.flows[flow].paced.is_none_or(|paced| paced > wakes) {
                        self.flows[flow].paced = Some(wakes);
                        self.events.push(Reverse((wakes, Event::Paced { flow })));
                    }
                    break;
                }
                self.flows[flow].tokens -= 1.0;
                self.flows[flow].in_flight += PACKET;
                self.enter(flow, now);
            }
        }
    }

    /// Fill `flow`'s pacer for the time since it was last: its rate, in
    /// packets a second.
    fn fill(&mut self, flow: usize, now: Instant) -> f64 {
        let round_trip = self.flows[flow].smoothed.unwrap_or(self.path.base).as_secs_f64();
        let window = (self.flows[flow].window.bytes() / PACKET) as f64;
        let rate = PACING_RATE * window / round_trip;
        let burst = (window * 0.001 / round_trip).clamp(BURST_PACKETS.0, BURST_PACKETS.1);
        let flow = &mut self.flows[flow];
        flow.tokens = (flow.tokens + now.duration_since(flow.filled).as_secs_f64() * rate).min(burst);
        flow.filled = now;
        rate
    }

    /// A packet of `flow` meets the bottleneck at `now`: dropped when the
    /// buffer is full, else through it, then maybe lost, then arrived.
    fn enter(&mut self, flow: usize, now: Instant) {
        let waits = self.free.saturating_duration_since(now);
        let base = self.base(now);
        if waits + self.sending > self.path.buffer {
            let found = now + waits + base + self.sending * 3;
            return self.events.push(Reverse((found, Event::Lost { flow, sent: now })));
        }
        self.free = self.free.max(now) + self.sending;
        if self.draw() % 1_000_000 < self.path.lost_per_million {
            let found = self.free + base + self.sending * 3;
            return self.events.push(Reverse((found, Event::Lost { flow, sent: now })));
        }
        self.events.push(Reverse((self.free + base / 2, Event::Arrived { flow, sent: now })));
    }

    fn happen(&mut self, now: Instant, event: Event) {
        match event {
            Event::Arrived { flow, sent } => self.arrived(now, flow, sent),
            Event::AckDue { flow, frame } => {
                if self.flows[flow].frames.len() as u64 == frame && !self.flows[flow].unacked.is_empty() {
                    self.acknowledge(now, flow);
                }
            }
            Event::Acked { flow, frame } => self.acked(now, flow, frame),
            Event::Lost { flow, sent } => self.lost(now, flow, sent),
            Event::Competing => self.flows[1].active = !self.flows[1].active,
            Event::Paced { flow } => {
                if self.flows[flow].paced == Some(now) {
                    self.flows[flow].paced = None;
                    self.fill(flow, now);
                    // What rounding left short of a packet is the one the wait was for.
                    self.flows[flow].tokens = self.flows[flow].tokens.max(1.0);
                }
            }
        }
    }

    /// The other end acknowledges at once every `acked_every`th packet,
    /// and a lone one after [`ACK_DELAY`].
    fn arrived(&mut self, now: Instant, flow: usize, sent: Instant) {
        let every = if flow == 0 { self.path.acked_every } else { 1 };
        self.flows[flow].unacked.push(sent);
        if self.flows[flow].unacked.len() >= every {
            return self.acknowledge(now, flow);
        }
        if self.flows[flow].unacked.len() == 1 {
            let frame = self.flows[flow].frames.len() as u64;
            self.events.push(Reverse((now + ACK_DELAY, Event::AckDue { flow, frame })));
        }
    }

    /// An ACK frame for what `flow`'s other end holds unacknowledged goes
    /// back, half the base and the noise later, never before the last.
    fn acknowledge(&mut self, now: Instant, flow: usize) {
        let noise = self.noise();
        let comes = (now + self.base(now) / 2 + noise).max(self.flows[flow].last_acked);
        let frame = self.flows[flow].frames.len() as u64;
        let packets = std::mem::take(&mut self.flows[flow].unacked);
        self.flows[flow].frames.push(packets);
        self.flows[flow].last_acked = comes;
        self.events.push(Reverse((comes, Event::Acked { flow, frame })));
    }

    fn acked(&mut self, now: Instant, flow: usize, frame: u64) {
        let packets = std::mem::take(&mut self.flows[flow].frames[frame as usize]);
        let flow = &mut self.flows[flow];
        let newest = packets.iter().max().map_or(Duration::ZERO, |&sent| now - sent);
        let smoothed = flow.smoothed.map_or(newest, |smoothed| (smoothed * 7 + newest) / 8);
        flow.smoothed = Some(smoothed);
        let second = (now - self.start).as_secs() as usize;
        for &sent in &packets {
            flow.in_flight -= PACKET;
            flow.delivered += PACKET;
            flow.each_second[second] += PACKET;
            flow.window.acknowledged(now, sent, smoothed);
        }
        flow.window.end_acks(now, flow.in_flight);
    }

    fn lost(&mut self, now: Instant, flow: usize, sent: Instant) {
        let flow = &mut self.flows[flow];
        flow.in_flight -= PACKET;
        flow.window.lost(now, sent);
    }

    /// Keystrokes typed until `now`, each with what it waits at the
    /// bottleneck.
    fn type_until(&mut self, now: Instant) {
        while self.next_keystroke <= now {
            self.waits.push(self.free.saturating_duration_since(self.next_keystroke));
            self.next_keystroke += KEYSTROKE_EVERY;
        }
    }

    fn base(&self, now: Instant) -> Duration {
        match self.path.route_change {
            Some((from, base)) if now >= self.start + from => base,
            _ => self.path.base,
        }
    }

    fn noise(&mut self) -> Duration {
        if self.path.noise.is_zero() {
            return Duration::ZERO;
        }
        let unit = (self.draw() >> 11) as f64 / (1u64 << 53) as f64;
        self.path.noise.mul_f64(-(1.0 - unit).ln())
    }

    /// The next of a fixed sequence of pseudo-random numbers (xorshift*),
    /// so every run of a path is the same.
    fn draw(&mut self) -> u64 {
        let mut x = self.random;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.random = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn finish(mut self) -> Run {
        let link = self.path.bits_per_second as f64 / 8.0;
        let share = |flow: &Flow| flow.delivered as f64 / (link * self.path.seconds as f64);
        self.waits.sort();
        Run {
            carried: share(&self.flows[0]),
            competing_carried: self.flows.get(1).map_or(0.0, share),
            each_second: self.flows[0].each_second.iter().map(|&bytes| bytes as f64 / link).collect(),
            waits: self.waits,
        }
    }
}
