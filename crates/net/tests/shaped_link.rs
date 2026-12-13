//! A link between two machines on loopback shaped as a real path is: a
//! bottleneck of a set rate each way with a drop-tail buffer behind it, a
//! round trip, a largest datagram, and random loss. What a congestion
//! controller does to the bottleneck's queue, and so to a keystroke's echo
//! waiting in it, is then measured with no root, no traffic control and no
//! namespaces.
//!
//! It stands in front of one machine, as [`crate::network::Network`] does:
//! what arrives at its front from a sender goes on to the machine from a
//! socket of the link's own for that sender, and what the machine answers
//! there goes back out of the front. Every datagram one way passes the one
//! bottleneck of that way, whichever sender's it is, so two connections
//! across the link share its queue as they would a hotel's Wi-Fi.
//!
//! The bottleneck is worked out, not timed: when a datagram leaves it
//! follows from when it arrived, the backlog ahead of it and the rate, so
//! the queue it waits in is exact however loaded the machine is. Only its
//! delivery, at that departure and half the round trip, waits on a timer
//! (tokio's, to the millisecond), on a thread and runtime of the link's
//! own, so nothing the test runs holds it up. Its queues are bounded by
//! the buffer: a datagram that doesn't fit is dropped, as at a router.
//! It can be cut, both ways at once, as a Wi-Fi drops: everything that
//! arrives meanwhile is dropped.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::time::Instant;

/// The most senders the link passes datagrams for.
const SENDERS: usize = 16;

/// What an IPv4 and a UDP header add to each datagram on the wire.
const HEADERS: u64 = 28;

/// The largest datagram it carries: what fits an Ethernet frame of 1500
/// bytes with its headers. A bigger one is dropped, as a path drops what
/// it can't carry, so QUIC's search for the largest packet ends where a
/// real path's would.
const LARGEST: usize = 1500 - HEADERS as usize;

/// The socket buffers its sockets ask for, so a burst a sender's pacing
/// lets go is queued by the bottleneck, not dropped by the kernel first.
const SOCKET_BUFFER: usize = 4 << 20;

/// How a link is shaped, each way alike.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    /// The bottleneck's rate, in bits a second.
    pub rate: u64,
    /// The round trip with nothing queued, half of it each way.
    pub round_trip: Duration,
    /// How much the bottleneck's buffer holds, as the time it takes to
    /// empty at the rate.
    pub buffer: Duration,
    /// Of every million datagrams, how many are lost on the way.
    pub lost_per_million: u32,
}

impl Shape {
    /// A hotel's Wi-Fi, or a phone's uplink: 20 Mbit/s, a 60 ms round
    /// trip, and a buffer that holds 200 ms, as consumer routers and
    /// modems commonly do; nothing lost.
    pub const HOTEL: Shape = Shape {
        rate: 20_000_000,
        round_trip: Duration::from_millis(60),
        buffer: Duration::from_millis(200),
        lost_per_million: 0,
    };

    /// This shape, losing 1% of datagrams each way.
    pub const fn lossy(self) -> Shape {
        Shape { lost_per_million: 10_000, ..self }
    }

    /// This shape, its round trip `round_trip`.
    pub const fn with_round_trip(self, round_trip: Duration) -> Shape {
        Shape { round_trip, ..self }
    }

    /// How long `bytes` take to leave the bottleneck.
    fn sending(&self, bytes: u64) -> Duration {
        Duration::from_nanos(bytes * 8 * 1_000_000_000 / self.rate)
    }
}

/// A shaped link in front of one machine. Dropping it stops it.
pub struct ShapedLink {
    /// Where the machine behind it is reached.
    pub front: SocketAddr,
    toward: Arc<Bottleneck>,
    back: Arc<Bottleneck>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    running: Option<std::thread::JoinHandle<()>>,
}

impl ShapedLink {
    /// A link shaped as `shape` in front of the machine listening at
    /// `machine`.
    pub fn to(machine: SocketAddr, shape: Shape) -> ShapedLink {
        let front = bound();
        let at = front.local_addr().unwrap();
        // Seeded apart, so the two ways lose apart. Each way draws the same
        // numbers every run, but which datagram meets which draw follows
        // the order they come in, which timing varies: the share lost is
        // fixed, not which ones.
        let toward = Arc::new(Bottleneck::new(shape, 0x9e37_79b9_7f4a_7c15));
        let back = Arc::new(Bottleneck::new(shape, 0xd1b5_4a32_d192_ed03));
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let ways = (toward.clone(), back.clone());
        let running = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async move {
                let front = Arc::new(UdpSocket::from_std(front).unwrap());
                let passing = tokio::spawn(pass(front, machine, ways));
                let _ = stopped.await;
                passing.abort();
            });
        });
        ShapedLink { front: at, toward, back, stop: Some(stop), running: Some(running) }
    }

    /// How long a datagram arriving now would wait in the queue toward the
    /// machine, and in the one back from it.
    pub fn queued(&self) -> (Duration, Duration) {
        let now = Instant::now();
        (self.toward.queued(now), self.back.queued(now))
    }

    /// What the link has passed and dropped toward the machine, and back.
    pub fn counts(&self) -> (Counts, Counts) {
        (self.toward.counts(), self.back.counts())
    }

    /// Cut the link both ways: every datagram that arrives is dropped
    /// until it heals ([`ShapedLink::heal`]).
    pub fn cut(&self) {
        self.toward.cut.store(true, Ordering::Relaxed);
        self.back.cut.store(true, Ordering::Relaxed);
    }

    /// Put a cut link back.
    pub fn heal(&self) {
        self.toward.cut.store(false, Ordering::Relaxed);
        self.back.cut.store(false, Ordering::Relaxed);
    }
}

impl Drop for ShapedLink {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(running) = self.running.take() {
            let _ = running.join();
        }
    }
}

/// What one way of a link did with the datagrams it was given.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub passed: u64,
    /// Dropped because the buffer was full.
    pub overflowed: u64,
    /// Lost at random, as the shape says.
    pub lost: u64,
    /// Dropped for being bigger than the link carries.
    pub too_big: u64,
}

/// One way's bottleneck: its backlog, worked out, and what it counted.
struct Bottleneck {
    shape: Shape,
    state: Mutex<Backlog>,
    passed: AtomicU64,
    overflowed: AtomicU64,
    lost: AtomicU64,
    too_big: AtomicU64,
    /// The link is cut ([`ShapedLink::cut`]).
    cut: AtomicBool,
}

struct Backlog {
    /// When the last datagram it took has left: the end of its backlog.
    free_at: Instant,
    /// The state of the random numbers that decide what is lost.
    random: u64,
}

impl Bottleneck {
    fn new(shape: Shape, seed: u64) -> Bottleneck {
        let state = Mutex::new(Backlog { free_at: Instant::now(), random: seed });
        let zero = || AtomicU64::new(0);
        let cut = AtomicBool::new(false);
        Bottleneck { shape, state, passed: zero(), overflowed: zero(), lost: zero(), too_big: zero(), cut }
    }

    /// When a datagram of `len` bytes arriving at `now` reaches the other
    /// side: `None` when it is dropped or lost.
    fn admit(&self, now: Instant, len: usize) -> Option<Instant> {
        if self.cut.load(Ordering::Relaxed) {
            return None;
        }
        if len > LARGEST {
            self.too_big.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let mut backlog = self.state.lock().unwrap();
        let waits = backlog.free_at.saturating_duration_since(now);
        if waits + self.shape.sending(len as u64 + HEADERS) > self.shape.buffer {
            self.overflowed.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        // A datagram lost on the way took its time at the bottleneck first.
        backlog.free_at = backlog.free_at.max(now) + self.shape.sending(len as u64 + HEADERS);
        if backlog.lost() < u64::from(self.shape.lost_per_million) {
            self.lost.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        self.passed.fetch_add(1, Ordering::Relaxed);
        Some(backlog.free_at + self.shape.round_trip / 2)
    }

    fn queued(&self, now: Instant) -> Duration {
        self.state.lock().unwrap().free_at.saturating_duration_since(now)
    }

    fn counts(&self) -> Counts {
        let read = |count: &AtomicU64| count.load(Ordering::Relaxed);
        Counts {
            passed: read(&self.passed),
            overflowed: read(&self.overflowed),
            lost: read(&self.lost),
            too_big: read(&self.too_big),
        }
    }
}

impl Backlog {
    /// The next of a fixed sequence of numbers below a million
    /// (xorshift64*).
    fn lost(&mut self) -> u64 {
        let mut x = self.random;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.random = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d) % 1_000_000
    }
}

/// A datagram on its way: when it arrives, what it is, and where it goes
/// from which socket.
struct OnTheWay {
    at: Instant,
    datagram: Vec<u8>,
    from: Arc<UdpSocket>,
    to: SocketAddr,
}

/// One sender's way through: the link's socket for it toward the machine,
/// and the task passing back what the machine answers there.
struct Flow {
    socket: Arc<UdpSocket>,
    back: tokio::task::JoinHandle<()>,
}

impl Drop for Flow {
    fn drop(&mut self) {
        self.back.abort();
    }
}

/// Pass what reaches `front` on to `machine`, each sender from a socket of
/// its own, and the answers back, each way through its bottleneck.
async fn pass(front: Arc<UdpSocket>, machine: SocketAddr, (toward, back): (Arc<Bottleneck>, Arc<Bottleneck>)) {
    // Unbounded, but never longer than the buffer and a round trip's
    // worth of datagrams: the bottleneck admits no more.
    let (to_machine, delivering_toward) = mpsc::unbounded_channel();
    let (to_senders, delivering_back) = mpsc::unbounded_channel();
    let _toward = Delivering(tokio::spawn(deliver(delivering_toward)));
    let _back = Delivering(tokio::spawn(deliver(delivering_back)));
    let mut flows: HashMap<SocketAddr, Flow> = HashMap::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let Ok((len, sender)) = front.recv_from(&mut buf).await else { return };
        let now = Instant::now();
        if !flows.contains_key(&sender) && flows.len() < SENDERS {
            let socket = Arc::new(UdpSocket::from_std(bound()).unwrap());
            let way = Way { bottleneck: back.clone(), on_the_way: to_senders.clone() };
            let passing_back = tokio::spawn(pass_back(socket.clone(), front.clone(), sender, way));
            flows.insert(sender, Flow { socket, back: passing_back });
        }
        let Some(flow) = flows.get(&sender) else { continue };
        if let Some(at) = toward.admit(now, len) {
            let datagram = buf[..len].to_vec();
            let _ = to_machine.send(OnTheWay { at, datagram, from: flow.socket.clone(), to: machine });
        }
    }
}

/// One way through the link: its bottleneck, and where what it admits
/// goes to be delivered.
struct Way {
    bottleneck: Arc<Bottleneck>,
    on_the_way: mpsc::UnboundedSender<OnTheWay>,
}

/// What the machine answers on `flow` goes back out of `front` to
/// `sender`.
async fn pass_back(flow: Arc<UdpSocket>, front: Arc<UdpSocket>, sender: SocketAddr, way: Way) {
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let Ok((len, _)) = flow.recv_from(&mut buf).await else { return };
        if let Some(at) = way.bottleneck.admit(Instant::now(), len) {
            let datagram = buf[..len].to_vec();
            let _ = way.on_the_way.send(OnTheWay { at, datagram, from: front.clone(), to: sender });
        }
    }
}

/// Deliver each datagram at its time, in the order they come: the order
/// they left the bottleneck, so their times only grow.
async fn deliver(mut on_the_way: mpsc::UnboundedReceiver<OnTheWay>) {
    while let Some(OnTheWay { at, datagram, from, to }) = on_the_way.recv().await {
        tokio::time::sleep_until(at).await;
        let _ = from.send_to(&datagram, to).await;
    }
}

/// A delivering task, ended with the link.
struct Delivering(tokio::task::JoinHandle<()>);

impl Drop for Delivering {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A UDP socket on loopback at a port the OS picks, with room for bursts.
fn bound() -> std::net::UdpSocket {
    let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, None).unwrap();
    socket.set_recv_buffer_size(SOCKET_BUFFER).unwrap();
    socket.set_send_buffer_size(SOCKET_BUFFER).unwrap();
    socket.set_nonblocking(true).unwrap();
    socket.bind(&SocketAddr::from(([127, 0, 0, 1], 0)).into()).unwrap();
    socket.into()
}
