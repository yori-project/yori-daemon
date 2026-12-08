//! The socket beneath one connection dialed through a relay: quinn sends to its
//! machine's stable address and hears from it, and every packet goes on that
//! machine's dial at the dialer's place at the relay ([`super::place`]).
//!
//! Each dialed connection has an endpoint and a socket of its own, as a
//! direct one has, so it ends as a direct one does: the socket is
//! dropped once its connection has said its last (its close has gone out
//! and its endpoint is done), and only then is the dial let go. Several
//! connections to one machine share its dial; each hears every packet on
//! it, and its endpoint passes over those of the others, whose
//! connection ids it never made.
//!
//! Every packet goes through the relay, for the connection's life: one
//! that goes straight to the machine is another connection, on a socket
//! of its own ([`super::direct::straight`]).

use super::DialId;
use super::inbox::{Datagram, Inbox};
use super::packets::packets;
use super::place::Place;
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};
use std::io::{self, IoSliceMut};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use tokio::sync::watch;
use tokio::time::Instant;

/// What a dial brings one of the connections on it.
#[derive(Debug)]
pub(super) struct Route {
    heard: Inbox,
    /// When it last brought anything.
    last_heard: Mutex<Instant>,
    /// The relay ended the dial: nothing more goes or comes.
    ended: AtomicBool,
    /// Told once the dial ends.
    ends: watch::Sender<bool>,
}

impl Default for Route {
    fn default() -> Self {
        let (heard, ended, ends) = (Inbox::default(), AtomicBool::new(false), watch::channel(false).0);
        Route { heard, last_heard: Mutex::new(Instant::now()), ended, ends }
    }
}

impl Route {
    pub(super) fn heard(&self, datagram: Datagram) {
        *self.last_heard.lock().unwrap() = Instant::now();
        self.heard.put(datagram);
    }

    pub(super) fn end(&self) {
        self.ended.store(true, Ordering::Release);
        self.ends.send_replace(true);
    }
}

/// What the end that dialed a connection through a relay knows of the
/// dial beneath it: when it ends, and
/// when it last brought anything.
#[derive(Clone, Debug)]
pub(crate) struct DialHeard(Arc<Route>);

impl DialHeard {
    /// Once the relay has ended the dial.
    pub(crate) async fn ended(&self) {
        let mut ends = self.0.ends.subscribe();
        // The route is never dropped while this holds it.
        let _ = ends.wait_for(|ended| *ended).await;
    }

    /// When the dial last brought anything.
    pub(crate) fn last_heard(&self) -> Instant {
        *self.0.last_heard.lock().unwrap()
    }
}

pub(crate) struct DialSocket {
    place: Arc<Place>,
    dial: DialId,
    stable: SocketAddr,
    route: Arc<Route>,
}

impl std::fmt::Debug for DialSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DialSocket({:?} as {})", self.dial, self.stable)
    }
}

impl DialSocket {
    pub(super) fn new(place: Arc<Place>, dial: DialId, stable: SocketAddr, route: Arc<Route>) -> DialSocket {
        DialSocket { place, dial, stable, route }
    }

    /// The address quinn is to dial: its machine's stable address.
    pub(crate) fn stable(&self) -> SocketAddr {
        self.stable
    }

    /// The place it is at.
    pub(crate) fn place(&self) -> Arc<Place> {
        self.place.clone()
    }

    /// What tells of its dial.
    pub(crate) fn heard(&self) -> DialHeard {
        DialHeard(self.route.clone())
    }
}

impl Drop for DialSocket {
    fn drop(&mut self) {
        if !self.route.ended.load(Ordering::Acquire) {
            self.place.leave(self.dial, &self.route);
        }
    }
}

impl AsyncUdpSocket for DialSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(NeverFull)
    }

    /// Whatever quinn sends from here is for the one machine dialed.
    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        if self.route.ended.load(Ordering::Acquire) {
            return Ok(());
        }
        for packet in packets(transmit) {
            self.place.send(self.dial, packet);
        }
        Ok(())
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        self.route.heard.poll_take(cx, bufs, meta).map(Ok)
    }

    /// The place's UDP socket's: where a direct path would go out from.
    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.place.local())
    }

    /// A packet too big for a relay is dropped, never split.
    fn may_fragment(&self) -> bool {
        false
    }
}

/// A socket that never asks quinn to wait: what can't go is dropped.
#[derive(Debug)]
struct NeverFull;

impl UdpPoller for NeverFull {
    fn poll_writable(self: Pin<&mut Self>, _: &mut Context) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}
