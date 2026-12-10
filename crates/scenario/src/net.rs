//! The network between a run's machines: a userspace UDP
//! shim on loopback that adds latency, jitter, loss and partitions.
//!
//! A [`Link`] joins two ends (machines, or in the harness's own tests two
//! plain names). For each end it has a **front**: a UDP socket on
//! loopback, at a port the OS picks, where the other end reaches it. A
//! datagram that arrives at a front is passed on, from a socket of the
//! link's own (one per sender, as a router's address translation would
//! make, the **flow**), to the address that end listens at; what comes
//! back to that socket goes back out of the front to the sender. Nothing
//! else joins the two ends, so whatever the link does to a datagram is
//! what the network did to it.
//!
//! Each way (by the end that sent it) has its own conditions and its own
//! queue:
//!
//! - **latency**, and **jitter** on top of it (0 to the jitter, at random),
//!   at most [`MAX_DELAY`] together. Datagrams keep their order: one is
//!   never delivered before the one that arrived ahead of it.
//! - **loss**: each datagram that arrives while the way isn't cut is
//!   dropped with the given chance, by a generator seeded from the run's
//!   seed and the link's ends, so a run with the same seed loses the same
//!   datagrams of the same traffic.
//! - **partition**: everything that arrives while the way is cut is
//!   dropped, and so is anything still queued that falls due while it is,
//!   as a cable pulled out would lose what was on it. Healing lets the
//!   next datagram through; nothing dropped comes back.
//! - **a bounded queue**: at most [`QUEUE_DATAGRAMS`] datagrams or
//!   [`QUEUE_BYTES`] bytes waiting per way; past that a datagram is
//!   dropped, as a router's full queue drops.
//!
//! **Port unreachable** (Linux, where a
//! socket can be told). An end that is up with nothing bound where it
//! listens answers a datagram with ICMP "port unreachable", and a router
//! passes that back to the sender. The shim can't send ICMP, so it makes
//! the OS do it:
//!
//! - The end's answer **travels the link as its datagrams do**. A flow
//!   that hears it queues a refusal on the end's way, behind everything
//!   the end sent before: delayed by the way's latency and jitter, lost
//!   with its loss, dropped by a cut. So the first refusal takes the
//!   link's round trip, and what the end said last (a daemon's close)
//!   arrives ahead of it.
//! - When the refusal falls due, and the end still refuses a byte sent
//!   to it then (one that listens again is never refused for a daemon
//!   that has gone), its **front closes**: every datagram sent to its
//!   address is answered "port unreachable" by the OS itself. The
//!   address stays the link's meanwhile, held by a socket that takes
//!   datagrams from nobody, and what is still on its way to that
//!   address's senders goes out of that socket.
//! - The front **opens again**, and what it knew is forgotten, as soon
//!   as either way is cut (a partition says nothing, whatever the end
//!   said before it; once healed, the end is asked again), or the end
//!   stops refusing: the link sends it one byte every [`PROBE_EVERY`]
//!   while its front is closed (no QUIC packet is that short, so a
//!   daemon drops it unread). A sender whose own path died
//!   ([`Link::cuts_the_path_of`]) hears nothing from a closed front: a
//!   socket of the link's takes what it sends there, unread.
//!
//! What can't be had without sending ICMP: a closed front refuses *every*
//! datagram at once, so after the first refusal the ones that follow are
//! neither delayed nor lost with the link's loss, and the link sees none
//! of them (they are in no count). And the first datagram to an end that
//! just stopped listening is lost in silence, as it was the question.

mod forwarding;
mod front;
mod link;
mod link_end;
mod records;
mod seed;
mod shared;

pub use link_end::LinkEnd;
pub use records::{Counts, LinkRecord, NetRecord};
pub(crate) use seed::run_seed;

use front::Front;
use seed::Rng;

use crate::transcript::Steps;
use anyhow::{Result, bail};
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::{Notify, watch};
use tokio::task::AbortHandle;
use tokio::time::Instant;

/// The most datagrams waiting in one way of a link.
pub const QUEUE_DATAGRAMS: usize = 1024;

/// The most bytes waiting in one way of a link.
pub const QUEUE_BYTES: usize = 4 << 20;

/// The most a link delays a datagram: its latency and jitter together.
pub const MAX_DELAY: Duration = Duration::from_secs(10);

/// The most flows (senders) through one front of a link at once.
pub const FLOWS: usize = 32;

/// The most links in one run.
pub const LINKS: usize = 16;

/// No socket of the shim is ever on a port below this: well-known ports
/// and the ones a developer's own servers use are never touched. The OS
/// picks ports far above it; one below is given back and another taken.
pub const LOWEST_PORT: u16 = 10_000;

/// The longest partition [`Link::partitions_for`] holds: a scenario's
/// whole limit.
pub const MAX_PARTITION: Duration = crate::SCENARIO_TIMEOUT;

/// How often a front that refuses asks whether its end listens again.
pub const PROBE_EVERY: Duration = Duration::from_millis(25);

/// How long the end's answer to a byte sent to it is waited for: on
/// loopback "port unreachable" is back before the send returns, or
/// within a turn of the kernel's own work. One that came later would be
/// taken for an end that listens, so the front says nothing: the safe
/// mistake, put right by the next datagram.
const PROBE_WAIT: Duration = Duration::from_millis(5);

/// A receive buffer: the largest UDP datagram fits.
const DATAGRAM: usize = 64 << 10;

/// A task whose socket keeps failing gives up after this many errors in a
/// row, rather than spinning.
const MAX_ERRORS: u32 = 64;

/// The network of one run: its seed and its links. Cheap to clone.
#[derive(Clone)]
pub struct Net(Arc<NetInner>);

struct NetInner {
    seed: u64,
    steps: Option<Arc<Steps>>,
    links: Mutex<Vec<Link>>,
    closed: AtomicBool,
    own: Own,
}

/// The addresses of every socket this network has open, its fronts and
/// its flows: never a target, and never taken from, so no datagram can go
/// round a link (or two) for ever.
#[derive(Clone, Default)]
struct Own(Arc<Mutex<HashSet<SocketAddr>>>);

impl Own {
    fn add(&self, at: SocketAddr) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(at);
    }

    fn remove(&self, at: SocketAddr) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&at);
    }

    fn has(&self, at: SocketAddr) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).contains(&at)
    }
}

impl Net {
    /// A network of its own, outside any run (the shim's tests): links
    /// are made by name with [`Net::link`], and each end is told where it
    /// listens with [`Link::listens_at`]. It is closed when dropped.
    pub fn new(seed: u64) -> Net {
        Net::with(seed, None)
    }

    pub(crate) fn with(seed: u64, steps: Option<Arc<Steps>>) -> Net {
        Net(Arc::new(NetInner {
            seed,
            steps,
            links: Mutex::new(Vec::new()),
            closed: AtomicBool::new(false),
            own: Own::default(),
        }))
    }

    /// The seed every link's loss and jitter come from. A run's story and
    /// report say it; `YORI_SCENARIO_SEED` runs with it again.
    pub fn seed(&self) -> u64 {
        self.0.seed
    }

    /// The link between the ends called `a` and `b`, made the first time
    /// it is asked for (in either order). Its ends listen nowhere until
    /// [`Link::listens_at`] says where. Needs a tokio runtime.
    pub fn link(&self, a: &str, b: &str) -> Result<Link> {
        self.get_or_make(a, b, [Endpoint::default(), Endpoint::default()])
    }

    /// The link between two machines of the run: from `a`, `b` is reached
    /// at [`Link::address_of`]`(b)` and the other way round, each passed on
    /// to wherever that machine's daemon listens (its
    /// [`Machine::endpoint`](crate::Machine::endpoint)), at the time. It
    /// starts clean (no latency, loss or partition) and lasts the run.
    pub fn between(&self, a: &crate::Machine, b: &crate::Machine) -> Result<Link> {
        self.get_or_make(a.name(), b.name(), [a.endpoint_cell(), b.endpoint_cell()])
    }

    /// Every link so far, in the order they were made.
    pub fn links(&self) -> Vec<Link> {
        self.0.links.lock().unwrap().clone()
    }

    fn get_or_make(&self, a: &str, b: &str, targets: [Endpoint; 2]) -> Result<Link> {
        if a == b {
            bail!("a link joins two different ends, not {a} to itself");
        }
        if self.0.closed.load(Ordering::Acquire) {
            bail!("this run's network has been taken down");
        }
        let mut links = self.0.links.lock().unwrap();
        if let Some(l) = links.iter().find(|l| l.joins(a, b)) {
            return Ok(l.clone());
        }
        if links.len() >= LINKS {
            bail!("a run has at most {LINKS} links");
        }
        let link = Link::make([a.into(), b.into()], targets, self.0.seed, self.0.steps.clone(), self.0.own.clone())?;
        links.push(link.clone());
        Ok(link)
    }

    /// Take every link down: tasks stop, sockets close, counts stay for the
    /// story and the report. Never panics on a poisoned lock: destructors call it.
    pub(crate) fn close(&self) {
        self.0.closed.store(true, Ordering::Release);
        for l in self.0.links.lock().unwrap_or_else(PoisonError::into_inner).iter() {
            l.0.shared.close();
        }
    }

    /// The network as the run's story and report tell it.
    pub(crate) fn record(&self) -> NetRecord {
        let links = self.links().iter().map(Link::record_of).collect();
        NetRecord { seed: self.0.seed, links }
    }
}

impl Drop for NetInner {
    fn drop(&mut self) {
        for l in self.links.get_mut().unwrap_or_else(PoisonError::into_inner).drain(..) {
            l.0.shared.close();
        }
    }
}

/// Where an end listens, if it does: shared with its machine, which
/// learns it from its daemon, and read as each datagram arrives.
#[derive(Clone, Default)]
pub(crate) struct Endpoint(Arc<Mutex<Option<SocketAddr>>>);

impl Endpoint {
    pub fn get(&self) -> Option<SocketAddr> {
        *self.0.lock().unwrap()
    }

    /// Only ever a loopback address.
    pub fn set(&self, at: Option<SocketAddr>) -> Result<()> {
        if let Some(at) = at {
            loopback(at)?;
        }
        *self.0.lock().unwrap() = at;
        Ok(())
    }
}

/// Refuse anything but a loopback address with a port.
pub(crate) fn loopback(at: SocketAddr) -> Result<()> {
    if !at.ip().is_loopback() || at.port() == 0 {
        bail!("{at} isn't a loopback address with a port: the harness never reaches beyond loopback");
    }
    Ok(())
}

/// One link between two ends. Cheap to clone. Its conditions apply from
/// the next datagram on; each change is a step of the run.
#[derive(Clone)]
pub struct Link(Arc<LinkInner>);

struct LinkInner {
    shared: Arc<Shared>,
    steps: Option<Arc<Steps>>,
}

impl Drop for LinkInner {
    fn drop(&mut self) {
        self.shared.close();
    }
}

/// What a link's tasks share.
struct Shared {
    ends: [String; 2],
    /// `ways[s]`: what end `s` sends.
    ways: [Mutex<Way>; 2],
    /// Wakes the delivery task of a way.
    wake: [Notify; 2],
    /// Where each end listens.
    targets: [Endpoint; 2],
    /// `fronts[i]`: where the other end reaches end `i`.
    fronts: [Front; 2],
    /// The flows through each front, by sender.
    flows: [Mutex<HashMap<SocketAddr, Flow>>; 2],
    /// Senders whose own path died ([`Link::cuts_the_path_of`]): what they
    /// send, and what is sent back to them, is cut. At most [`FLOWS`].
    dead: Mutex<HashSet<SocketAddr>>,
    evicted: AtomicU64,
    /// The fronts' and deliveries' tasks.
    tasks: Mutex<Vec<AbortHandle>>,
    /// Bumped whenever a count changes.
    changed: watch::Sender<u64>,
    closed: AtomicBool,
    /// Every socket of the whole network, this link's among them.
    own: Own,
}

struct Flow {
    back: Arc<UdpSocket>,
    /// Where it passes datagrams on to: where its end listened when it
    /// was made.
    to: SocketAddr,
    task: AbortHandle,
    used: Instant,
}

/// The socket a queued datagram goes out of.
enum Out {
    /// A flow's own, towards the end it reaches.
    Flow(Arc<UdpSocket>),
    /// The front of this end, back to a sender: from its address,
    /// whichever socket has it when the datagram falls due.
    Front(usize),
}

#[derive(Clone, Copy, Default)]
struct Conditions {
    latency: Duration,
    jitter: Duration,
    /// The chance of losing a datagram, 0 to 1.
    loss: f64,
    cut: bool,
}

struct Way {
    conditions: Conditions,
    losing: Rng,
    jittering: Rng,
    queue: VecDeque<Queued>,
    bytes: usize,
    /// When the last datagram queued falls due: none may come before it.
    last_due: Option<Instant>,
    counts: Counts,
}

struct Queued {
    due: Instant,
    /// A refusal instead of a datagram: the end that sends on this way
    /// answered "port unreachable" from `to`. Nothing of `out` and
    /// `bytes` is sent for one.
    refusal: bool,
    out: Out,
    to: SocketAddr,
    bytes: Vec<u8>,
}

const LOOPBACK_V4: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
const LOOPBACK_V6: SocketAddr = SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 0);

/// A UDP socket on loopback at a port the OS picks, never below
/// [`LOWEST_PORT`]. Needs a tokio runtime.
fn bind(any: SocketAddr) -> Result<UdpSocket> {
    Ok(UdpSocket::from_std(bind_std(any)?)?)
}

/// [`bind`]'s socket, not yet tokio's (it doesn't block).
fn bind_std(any: SocketAddr) -> Result<std::net::UdpSocket> {
    for _ in 0..16 {
        let socket = std::net::UdpSocket::bind(any)?;
        let at = socket.local_addr()?;
        if !at.ip().is_loopback() {
            bail!("a shim socket was bound to {at}, not loopback");
        }
        if at.port() < LOWEST_PORT {
            continue;
        }
        socket.set_nonblocking(true)?;
        return Ok(socket);
    }
    bail!("the OS kept giving the shim ports below {LOWEST_PORT}")
}

#[cfg(test)]
mod tests;
