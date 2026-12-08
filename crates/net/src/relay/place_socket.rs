//! What the endpoint of one of a dialer's place's sockets reads and sends
//! through: the
//! socket's own UDP socket, behind its gate, which carries the place's
//! connection to the relay while the socket is the relay's, and the
//! direct paths found from it ([`super::direct`]).
//!
//! It reads the UDP socket for everyone: what comes from the relay is the
//! endpoint's own, a probe is answered and taken out by the place's paths,
//! and what comes from where a connection was dialed straight to goes to
//! that connection. Anything else is dropped: nothing here sends anywhere
//! else. The socket is bound to one address, so everything it sends goes
//! from there.

use super::direct::landed::SocketId;
use super::direct::paths::{Kept, Paths};
use super::gate::Gated;
use super::inbox::Datagram;
use super::sent_to::SentTo;
use bytes::Bytes;
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};
use std::io::{self, IoSliceMut};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};

pub(crate) struct PlaceSocket {
    udp: Arc<Gated>,
    /// Where the endpoint has sent: the relay's addresses.
    sent_to: SentTo,
    paths: Arc<Paths>,
    /// Its number among the place's sockets.
    id: SocketId,
    /// Where it is bound.
    local: SocketAddr,
    /// Whether the place's connection to the relay may go out of the
    /// endpoint: not once the place took its connection over from a fresh
    /// socket in its place, so nothing
    /// more of the connection it gave up leaves here.
    carries_relay: AtomicBool,
}

impl std::fmt::Debug for PlaceSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PlaceSocket({:?})", self.udp)
    }
}

impl PlaceSocket {
    /// The socket numbered `id` among a place's, bound at `local`, sending
    /// through `udp`.
    pub(crate) fn new(udp: Arc<Gated>, paths: Arc<Paths>, id: SocketId, local: SocketAddr) -> PlaceSocket {
        PlaceSocket { udp, sent_to: SentTo::default(), paths, id, local, carries_relay: AtomicBool::new(true) }
    }

    /// Nothing more of the place's connection to the relay goes out of
    /// it.
    pub(crate) fn gives_up_the_relay(&self) {
        self.carries_relay.store(false, Ordering::Release);
    }

    /// Of the `heard` datagrams the UDP socket gave, keep for the endpoint
    /// those from the relay, at the front of `bufs`, and pass on the rest:
    /// how many were kept.
    fn keep_the_relay_s(&self, bufs: &mut [IoSliceMut<'_>], meta: &mut [RecvMeta], heard: usize) -> usize {
        let mut kept = 0;
        for at in 0..heard {
            if !self.sent_to.hears_from(meta[at].addr) {
                self.pass_on(&mut bufs[at], &mut meta[at]);
                continue;
            }
            if kept != at {
                let (front, back) = bufs.split_at_mut(at);
                front[kept][..meta[at].len].copy_from_slice(&back[0][..meta[at].len]);
                meta[kept] = meta[at];
            }
            kept += 1;
        }
        kept
    }

    /// What isn't the relay's: what comes from where connections were
    /// dialed straight to goes to them.
    fn pass_on(&self, buf: &mut IoSliceMut<'_>, meta: &mut RecvMeta) {
        let Kept::Straight(from) = self.paths.sort(buf, meta, &self.udp, self.id) else { return };
        for bytes in buf[..meta.len].chunks(meta.stride.max(1)) {
            let datagram = Datagram { from, bytes: Bytes::copy_from_slice(bytes), ecn: meta.ecn };
            self.paths.heard_straight(from, &datagram);
        }
    }
}

impl AsyncUdpSocket for PlaceSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.udp.clone().create_io_poller()
    }

    /// Dropped, as a network drops it, once the place took its connection
    /// to the relay over from a fresh socket; else through the socket's
    /// gate and pair filter, as everything it sends.
    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        self.sent_to.sends_to(transmit.destination);
        if !self.carries_relay.load(Ordering::Acquire) {
            return Ok(());
        }
        self.udp.try_send(transmit)
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        loop {
            let heard = std::task::ready!(self.udp.poll_recv(cx, bufs, meta))?;
            let kept = self.keep_the_relay_s(bufs, meta, heard);
            if kept > 0 {
                return Poll::Ready(Ok(kept));
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.local)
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
