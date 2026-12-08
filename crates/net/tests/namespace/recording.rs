//! What a dialer's place's sockets send, recorded as they send it, in a
//! namespace: each socket is
//! numbered from 1 as it is made, with when and where it was bound, and
//! every datagram it sends is kept with the address it goes from (the one
//! it is bound to, unless the datagram names another) and where to. The
//! wire shows when a datagram crossed, not when it was sent: one may wait
//! for its new route's neighbour to answer.

use super::MOVED;
use crate::relay_support::WAIT;
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};
use std::io::IoSliceMut;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Instant;
use yori_net::relay::PlaceSockets;

/// The sockets a place made, and what they sent.
#[derive(Clone, Default)]
pub struct Recorded {
    /// When each socket was made, and where it is bound, in order.
    pub made: Arc<Mutex<Vec<(Instant, SocketAddr)>>>,
    pub sent: Arc<Mutex<Vec<Sent>>>,
}

impl Recorded {
    /// What makes a place's sockets so: each bound to the address it is
    /// asked for.
    pub fn placing(&self) -> PlaceSockets {
        let recorded = self.clone();
        Arc::new(move |ip| recorded.socket(std::net::UdpSocket::bind((ip, 0))?))
    }

    /// `socket`, recorded as the next.
    pub fn socket(&self, socket: std::net::UdpSocket) -> std::io::Result<Arc<dyn AsyncUdpSocket>> {
        let local = socket.local_addr()?;
        let udp =
            quinn::default_runtime().ok_or_else(|| std::io::Error::other("no runtime"))?.wrap_udp_socket(socket)?;
        let mut made = self.made.lock().unwrap();
        made.push((Instant::now(), local));
        let socket = Recording { udp, socket: made.len(), local, sent: self.sent.clone() };
        Ok(Arc::new(socket) as Arc<dyn AsyncUdpSocket>)
    }

    /// How many sockets were made so far.
    pub fn made(&self) -> usize {
        self.made.lock().unwrap().len()
    }
}

/// Where the sockets numbered up to `upto` sent after `since`, from
/// `from` (`None`: from anywhere).
pub fn sent_by_sockets_upto(
    sent: &Mutex<Vec<Sent>>,
    upto: usize,
    from: Option<IpAddr>,
    since: Instant,
) -> Vec<SocketAddr> {
    let sent = sent.lock().unwrap();
    let from_there = |s: &&Sent| from.is_none_or(|from| s.from == from);
    sent.iter().filter(|s| s.socket <= upto && s.at > since).filter(from_there).map(|s| s.to).collect()
}

/// Once the test says it moved this namespace.
pub async fn moved() {
    let line = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).map(|_| line)
    });
    let line = tokio::time::timeout(WAIT * 6, line).await.expect("never moved").unwrap().unwrap();
    assert_eq!(line.trim(), MOVED);
}

/// One datagram a place's socket sent: which socket, the local address it
/// went from, where to, when, and whether it was a QUIC long header (a
/// handshake's).
#[derive(Debug)]
pub struct Sent {
    pub socket: usize,
    pub from: IpAddr,
    pub to: SocketAddr,
    pub at: Instant,
    pub long_header: bool,
}

/// A place's socket that records what it sends, as it sends it.
#[derive(Debug)]
struct Recording {
    udp: Arc<dyn AsyncUdpSocket>,
    socket: usize,
    local: SocketAddr,
    sent: Arc<Mutex<Vec<Sent>>>,
}

impl AsyncUdpSocket for Recording {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.udp.clone().create_io_poller()
    }

    fn try_send(&self, transmit: &Transmit) -> std::io::Result<()> {
        let from = transmit.src_ip.unwrap_or(self.local.ip());
        let long_header = transmit.contents.first().is_some_and(|first| first & 0x80 != 0);
        let sent = Sent { socket: self.socket, from, to: transmit.destination, at: Instant::now(), long_header };
        self.sent.lock().unwrap().push(sent);
        self.udp.try_send(transmit)
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<std::io::Result<usize>> {
        self.udp.poll_recv(cx, bufs, meta)
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.udp.local_addr()
    }

    fn max_transmit_segments(&self) -> usize {
        self.udp.max_transmit_segments()
    }

    fn max_receive_segments(&self) -> usize {
        self.udp.max_receive_segments()
    }

    fn may_fragment(&self) -> bool {
        self.udp.may_fragment()
    }
}
