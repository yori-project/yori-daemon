//! The socket of the endpoint a listener reaches its relay from: the
//! listener's own UDP socket, shared.
//! What it sends goes out on that socket as it is. What that socket hears
//! is read by the listener's endpoint, which leaves here whatever came
//! from an address this one has sent to ([`Beside::hears_from`],
//! [`SentTo`]): only the relay is ever sent to from here.
//!
//! The connection to the relay has an endpoint of its own, and doesn't
//! share the listener's, so that a listener that closes still tells the
//! machines it reached through the relay: its closes go out through a
//! connection to the relay that is still open. Each connection to the
//! relay sends only from the local address it was first heard on
//! ([`SentFrom`]), which for the one sending now is
//! the listener's relay source.

use super::gate::Gated;
use super::inbox::{Datagram, Inbox};
use super::sent_from::SentFrom;
use super::sent_to::SentTo;
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};
use std::io::{self, IoSliceMut};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

pub(crate) struct Beside {
    /// The listener's UDP socket, behind its gate.
    udp: Arc<Gated>,
    heard: Inbox,
    /// Where this endpoint has sent: the relay's addresses.
    sent_to: SentTo,
    sent_from: SentFrom,
}

impl std::fmt::Debug for Beside {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Beside({:?})", self.udp)
    }
}

impl Beside {
    pub(crate) fn new(udp: Arc<Gated>) -> Beside {
        Beside { udp, heard: Inbox::default(), sent_to: SentTo::default(), sent_from: SentFrom::default() }
    }

    /// Whether a datagram from `from` is this endpoint's: it has sent
    /// there.
    pub(crate) fn hears_from(&self, from: SocketAddr) -> bool {
        self.sent_to.hears_from(from)
    }

    /// The local address the connection to the relay sending now was
    /// heard on: the relay source, over UDP.
    pub(crate) fn heard_on(&self) -> Option<std::net::IpAddr> {
        self.sent_from.heard_on().map(|ip| ip.to_canonical())
    }

    /// The listener's socket heard `datagram`, which is this endpoint's,
    /// on the local address `local`.
    pub(crate) fn heard(&self, datagram: Datagram, local: Option<std::net::IpAddr>) {
        self.sent_from.heard(&datagram.bytes, local);
        self.heard.put(datagram);
    }
}

impl AsyncUdpSocket for Beside {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.udp.clone().create_io_poller()
    }

    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        self.sent_to.sends_to(transmit.destination);
        let src_ip = self.sent_from.source(transmit.contents).or(transmit.src_ip);
        self.udp.send_to_the_relay(&Transmit { src_ip, ..*transmit })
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
        self.udp.local_addr()
    }

    fn max_transmit_segments(&self) -> usize {
        self.udp.max_transmit_segments()
    }

    fn may_fragment(&self) -> bool {
        self.udp.may_fragment()
    }
}
