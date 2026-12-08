//! The socket beneath a connection dialed straight to a machine from a
//! dialer's place at a relay: it goes out of the place's UDP socket, the one whose
//! probes found the path, so it passes the routers they opened it
//! through, and it hears what the place's socket hears from there
//! ([`super::paths::Paths::straight`]). It needs nothing of the relay:
//! the connection lasts while the path does, whatever becomes of the
//! relay.

use super::tag::Tag;
use crate::relay::inbox::Inbox;
use crate::relay::place::Place;
use crate::relay::place::socket::Socket;
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};
use std::io::{self, IoSliceMut};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

pub(crate) struct StraightSocket {
    /// Held while the connection lasts: the place closes the socket when
    /// its epoch ends.
    _place: Arc<Place>,
    /// The place's socket it was made on: it keeps to it, bound to one
    /// address within one epoch, and keeps what reads it.
    socket: Arc<Socket>,
    to: SocketAddr,
    /// What its connection's ids start with, by which what comes from
    /// `to` is told to be its.
    tag: Tag,
    heard: Arc<Inbox>,
}

impl std::fmt::Debug for StraightSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "StraightSocket(to {})", self.to)
    }
}

impl StraightSocket {
    pub(crate) fn new(
        place: Arc<Place>,
        socket: Arc<Socket>,
        to: SocketAddr,
        tag: Tag,
        heard: Arc<Inbox>,
    ) -> StraightSocket {
        StraightSocket { _place: place, socket, to, tag, heard }
    }

    /// The number of the place's socket it goes out of.
    #[cfg(test)]
    pub(crate) fn socket_id(&self) -> crate::relay::direct::landed::SocketId {
        self.socket.id
    }

    /// The configuration of its connection's endpoint: ids with its tag.
    pub(crate) fn endpoint_config(&self) -> quinn::EndpointConfig {
        self.tag.endpoint_config()
    }
}

impl AsyncUdpSocket for StraightSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.socket.udp.clone().create_io_poller()
    }

    /// Whatever quinn sends from here is for the one address dialed, out
    /// of the socket the path was proved on, through its gate and pair
    /// filter: never from another network, nor by a route its address
    /// isn't on.
    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        self.socket.udp.try_send(&Transmit { destination: self.to, src_ip: None, ..*transmit })
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        self.heard.poll_take(cx, bufs, meta).map(Ok)
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.socket.local)
    }

    fn may_fragment(&self) -> bool {
        self.socket.udp.may_fragment()
    }
}
