//! A network between two machines on loopback that a test can cut: the
//! direct path a connection through a relay may move to.
//!
//! It has a front, where one machine reaches the other: what arrives
//! there from a sender is passed on to the machine from a socket of the
//! network's own for that sender (as a router's address translation
//! would make), and what comes back to that socket goes back out of the
//! front to the sender. While it is cut, nothing passes either way; it
//! can also pass the probes of going direct alone, and drop the QUIC
//! packets beside them, or hold each datagram a while, as a slow path
//! does. And it can give every sender a new socket, so the machine hears
//! it from a new address, as when the sender's network changes.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::Duration;
use tokio::net::UdpSocket;

/// The most senders a network passes datagrams for.
const SENDERS: usize = 8;

pub struct Network {
    /// Where the machine behind it is reached.
    pub front: SocketAddr,
    shared: Arc<Shared>,
    passing: tokio::task::JoinHandle<()>,
}

/// What the network does to each datagram, and how many it passed.
#[derive(Default)]
struct Shared {
    passes: AtomicU8,
    passed: AtomicU64,
    /// How long each datagram takes to pass, in milliseconds.
    delay_ms: AtomicU64,
    /// How many times every sender was given a new socket.
    rebound: AtomicU64,
}

/// What it passes.
const EVERYTHING: u8 = 0;
const NOTHING: u8 = 1;
const PROBES: u8 = 2;

impl Shared {
    /// Whether `datagram` passes now, counting it if it does.
    fn passes(&self, datagram: &[u8]) -> bool {
        let passes = match self.passes.load(Ordering::Relaxed) {
            EVERYTHING => true,
            PROBES => crate::wire::probe_id(datagram).is_some(),
            _ => false,
        };
        if passes {
            self.passed.fetch_add(1, Ordering::Relaxed);
        }
        passes
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        self.passing.abort();
    }
}

impl Network {
    /// A network in front of the machine listening at `machine`.
    pub async fn to(machine: SocketAddr) -> Network {
        let front = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let shared = Arc::new(Shared::default());
        let at = front.local_addr().unwrap();
        let passing = tokio::spawn(pass(front, machine, shared.clone()));
        Network { front: at, shared, passing }
    }

    /// Nothing passes from now on.
    pub fn cut(&self) {
        self.shared.passes.store(NOTHING, Ordering::Relaxed);
    }

    /// Everything passes again.
    pub fn heal(&self) {
        self.shared.passes.store(EVERYTHING, Ordering::Relaxed);
    }

    /// Only probes pass from now on: no QUIC packet does.
    pub fn passes_only_probes(&self) {
        self.shared.passes.store(PROBES, Ordering::Relaxed);
    }

    /// Each datagram takes `delay` to pass from now on, each way.
    pub fn delays(&self, delay: Duration) {
        self.shared.delay_ms.store(delay.as_millis() as u64, Ordering::Relaxed);
    }

    /// Every sender goes on from a new socket of the network's: the
    /// machine hears it from a new address from now on.
    pub fn rebinds(&self) {
        self.shared.rebound.fetch_add(1, Ordering::Relaxed);
    }

    /// How many datagrams it has passed, both ways.
    pub fn passed(&self) -> u64 {
        self.shared.passed.load(Ordering::Relaxed)
    }
}

/// One sender's way through: the network's socket for it, and the task
/// passing back what the machine answers there.
struct Flow {
    socket: Arc<UdpSocket>,
    back: tokio::task::JoinHandle<()>,
}

impl Drop for Flow {
    fn drop(&mut self) {
        self.back.abort();
    }
}

/// Pass what reaches `front` on to `machine`, each sender from a socket
/// of its own, and the answers back.
async fn pass(front: Arc<UdpSocket>, machine: SocketAddr, shared: Arc<Shared>) {
    let mut flows: HashMap<SocketAddr, Flow> = HashMap::new();
    let mut buf = vec![0u8; 2048];
    let mut rebound = 0;
    loop {
        let Ok((len, sender)) = front.recv_from(&mut buf).await else { return };
        if shared.rebound.load(Ordering::Relaxed) != rebound {
            rebound = shared.rebound.load(Ordering::Relaxed);
            flows.clear();
        }
        if !shared.passes(&buf[..len]) {
            continue;
        }
        if !flows.contains_key(&sender) && flows.len() < SENDERS {
            let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
            let back = tokio::spawn(pass_back(socket.clone(), front.clone(), sender, shared.clone()));
            flows.insert(sender, Flow { socket, back });
        }
        if let Some(flow) = flows.get(&sender) {
            send_later(&shared, flow.socket.clone(), buf[..len].to_vec(), machine);
        }
    }
}

/// What the machine answers on `flow` goes back out of `front` to
/// `sender`.
async fn pass_back(flow: Arc<UdpSocket>, front: Arc<UdpSocket>, sender: SocketAddr, shared: Arc<Shared>) {
    let mut buf = vec![0u8; 2048];
    loop {
        let Ok((len, _)) = flow.recv_from(&mut buf).await else { return };
        if shared.passes(&buf[..len]) {
            send_later(&shared, front.clone(), buf[..len].to_vec(), sender);
        }
    }
}

/// Send `datagram` to `to` from `socket` once the network's delay is
/// over: at once, without one. One still on its way when the network is
/// cut is lost, as on a cable pulled out.
fn send_later(shared: &Arc<Shared>, socket: Arc<UdpSocket>, datagram: Vec<u8>, to: SocketAddr) {
    let delay = Duration::from_millis(shared.delay_ms.load(Ordering::Relaxed));
    if delay.is_zero() {
        let _ = socket.try_send_to(&datagram, to);
        return;
    }
    let shared = shared.clone();
    tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        if shared.passes.load(Ordering::Relaxed) != NOTHING {
            let _ = socket.send_to(&datagram, to).await;
        }
    });
}
