//! A socket's wrapper at either end:
//! its gate, and its pair filter. Everything
//! the socket sends goes through it, whoever sends it (the connection to
//! the relay, connections dialed straight, probes). Once the gate is
//! closed every transmit is discarded, so a socket of an ended epoch
//! closes silently: not even quinn's own `CONNECTION_CLOSE` leaves it.
//! While it is open, a transmit goes only on a pair its filter holds the
//! send rule for ([`PairFilter`]). A listener's gate is never closed.

use crate::relay::direct::pair_filter::{Admitted, PairFilter};
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};
use std::io::{self, IoSliceMut};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};

pub(crate) struct Gated {
    udp: Arc<dyn AsyncUdpSocket>,
    closed: AtomicBool,
    filter: Arc<PairFilter>,
}

impl std::fmt::Debug for Gated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Gated({:?})", self.udp)
    }
}

impl Gated {
    pub(crate) fn new(udp: Arc<dyn AsyncUdpSocket>, filter: Arc<PairFilter>) -> Gated {
        Gated { udp, closed: AtomicBool::new(false), filter }
    }

    /// Its pair filter.
    pub(crate) fn filter(&self) -> &Arc<PairFilter> {
        &self.filter
    }

    /// Close the gate: from now on nothing leaves.
    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Send `transmit` of the connection to the relay a listener's socket
    /// carries beside its own, as its filter admits that
    /// ([`PairFilter::admit_to_the_relay`]).
    pub(crate) fn send_to_the_relay(&self, transmit: &Transmit) -> io::Result<()> {
        if self.is_closed() {
            return Ok(());
        }
        match self.filter.admit_to_the_relay(transmit.src_ip, transmit.destination) {
            Admitted::Send { src_ip } => self.udp.try_send(&Transmit { src_ip, ..*transmit }),
            Admitted::Discard => Ok(()),
        }
    }
}

impl AsyncUdpSocket for Gated {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.udp.clone().create_io_poller()
    }

    /// Discarded once closed, or on a pair the filter doesn't hold the
    /// send rule for, as a network drops a datagram.
    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        if self.is_closed() {
            return Ok(());
        }
        match self.filter.admit(transmit.src_ip, transmit.destination) {
            Admitted::Send { src_ip } => self.udp.try_send(&Transmit { src_ip, ..*transmit }),
            Admitted::Discard => Ok(()),
        }
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        self.udp.poll_recv(cx, bufs, meta)
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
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
