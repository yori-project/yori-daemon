//! The socket beneath a listener's endpoint: its one UDP
//! socket, and the listener's connection to its relay while it has one.
//! quinn sends to and hears from direct addresses on the UDP socket, as
//! it always did, and stable addresses ([`super::stable`]) through the
//! relay, a packet at a time, and can't tell which is which.
//!
//! Which way a packet goes is decided here and nowhere else: by the
//! address quinn sends it to. A stable address goes through the relay,
//! and any other goes direct: a connection that moves to a direct path is
//! a new connection, straight here ([`super::direct`]).

use super::arrivals::{Arrival, Arrivals, Arrived, Quiet};
use super::beside::Beside;
use super::direct::landed::SocketId;
use super::direct::pair_filter::{Admitted, PairFilter, Scope};
use super::direct::paths::{Kept, Paths};
use super::gate::Gated;
use super::inbox::{self, Datagram};
use super::packets::packets;
use super::stable::{canonical, is_stable};
use super::{DialId, Event, Link, Over, Reached};
use crate::quic::Said;
use bytes::Bytes;
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};
use std::io::{self, IoSliceMut};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Instant;
use tokio::sync::watch;

/// What the log says, once a minute at most, while the relay holds this
/// machine's packets back.
const LIMITING: &str = "yori: the relay is holding this machine's packets back: it is past the relay's limits";

pub(crate) struct ListenSocket {
    udp: Arc<dyn AsyncUdpSocket>,
    /// The UDP socket behind its pair filter: what the endpoint
    /// beside this one sends to the relay, and
    /// every probe, goes through it; what the listener's own endpoint sends
    /// goes by its filter where it is a flow of going direct's.
    gated: Arc<Gated>,
    /// The endpoint that reaches the relay on this UDP socket.
    beside: Arc<Beside>,
    relayed: Mutex<Relayed>,
    /// How many times the listener has come to a relay: until the first
    /// nothing but the UDP socket is looked at.
    came_to_a_relay: AtomicUsize,
    /// The endpoint's task, as it last waited for something to hear: it
    /// is woken when there is a relay to hear from as well.
    reader: Mutex<Option<Waker>>,
    /// Whether the relay is read before the UDP socket at the next look.
    /// They take turns, so neither can keep the other from being heard,
    /// however much it brings.
    relay_first: AtomicBool,
    /// How long a dial may bring nothing before it makes way for another.
    quiet: Quiet,
    /// Told when the connection to the relay is found over
    /// ([`ListenSocket::lost`]).
    lost: tokio::sync::Notify,
    /// Whether the listener has a connection to its relay, for whoever
    /// watches. Changed only with `relayed` held, so it says what that
    /// says.
    listening: watch::Sender<bool>,
    /// Counts the times the relay was found not answering, for whatever follows
    /// the listener.
    unanswered: watch::Sender<u64>,
    said: Arc<Said>,
    /// The direct paths of the dials that arrived through the relay.
    paths: Arc<Paths>,
    /// The connections that arrived through the relay, and what was sent
    /// to each so far: closed before the listener leaves for another relay
    /// ([`ListenSocket::close_relayed`]).
    relayed_connections: Mutex<RelayedConnections>,
    /// Told each time something is sent through the relay.
    relayed_sent: tokio::sync::Notify,
    /// Where the connection to the relay goes out from, as last found
    /// ([`beneath::RelaySource`]).
    relay_source: Mutex<Option<beneath::RelaySource>>,
}

/// The connections that arrived through the relay, while their holders
/// keep them, each with the stable address its packets go to, and how
/// many datagrams went to each stable address.
///
/// quinn's driver holds a connection's lock while it sends through the
/// relay, which takes this lock ([`ListenSocket::send_relayed`]): so
/// nothing asks quinn anything while this is held, nor lets the last hold
/// on a connection go (its drop takes the connection's lock too).
#[derive(Default)]
struct RelayedConnections {
    open: Vec<(SocketAddr, std::sync::Weak<RelayedConnection>)>,
    sent: std::collections::HashMap<SocketAddr, u64>,
}

/// A connection that arrived through the relay, as its holder keeps it
/// ([`ListenSocket::arrived_through_the_relay`]): only weakly held here,
/// as its endpoint holds this socket.
pub(crate) struct RelayedConnection(quinn::Connection);

/// The listener's side of its relay.
#[derive(Default)]
struct Relayed {
    /// The connection to the relay that listens for this machine's key.
    at: Option<Reached>,
    arrivals: Arrivals,
    /// How many times the listener was told to leave its relay, or to
    /// stay away from it: a connection made before the last time is not
    /// taken ([`ListenSocket::listens_at`]).
    left: u64,
    /// The listener is leaving the relay it is at: what it sends there
    /// goes in order, so its closes reach the far ends before its
    /// `Leaving` ([`ListenSocket::is_leaving`]).
    leaving: bool,
}

impl std::fmt::Debug for ListenSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ListenSocket({:?})", self.udp)
    }
}

impl ListenSocket {
    /// The socket over `udp`, with the direct paths `paths`, and the
    /// socket for the endpoint that reaches a relay from it. A relay that
    /// limits this machine is said through `said`.
    pub(crate) fn new(
        udp: Arc<dyn AsyncUdpSocket>,
        said: Arc<Said>,
        quiet: Quiet,
        paths: Arc<Paths>,
    ) -> (Arc<ListenSocket>, Arc<Beside>) {
        let networks_of = paths.clone();
        let bound = Some(paths.local().ip().to_canonical()).filter(|ip| !ip.is_unspecified());
        let filter = PairFilter::new(Scope::Listener { bound }, move || networks_of.networks());
        let gated = Arc::new(Gated::new(udp.clone(), filter));
        let beside = Arc::new(Beside::new(gated.clone()));
        let socket = ListenSocket {
            udp,
            gated,
            beside: beside.clone(),
            relayed: Mutex::default(),
            came_to_a_relay: AtomicUsize::new(0),
            reader: Mutex::default(),
            relay_first: AtomicBool::new(true),
            quiet,
            lost: tokio::sync::Notify::new(),
            listening: watch::channel(false).0,
            unanswered: watch::channel(0).0,
            said,
            paths,
            relayed_connections: Mutex::default(),
            relayed_sent: tokio::sync::Notify::new(),
            relay_source: Mutex::default(),
        };
        (Arc::new(socket), beside)
    }

    /// The listener is at its relay: dials to its key arrive on `to`.
    /// `since` is what [`ListenSocket::stays_away`] gave whoever made
    /// the connection. `Err`: the listener has been told to leave or stay
    /// away since, and the connection isn't taken but given back.
    pub(crate) fn listens_at(&self, to: Reached, since: u64) -> Result<(), Reached> {
        let mut relayed = self.relayed.lock().unwrap();
        if relayed.left != since {
            return Err(to);
        }
        relayed.arrivals.clear();
        relayed.at = Some(to);
        relayed.leaving = false;
        self.listening.send_replace(true);
        drop(relayed);
        self.came_to_a_relay.fetch_add(1, Ordering::AcqRel);
        // It waits on the UDP socket alone, and may hear nothing there.
        if let Some(reader) = self.reader.lock().unwrap().take() {
            reader.wake();
        }
        Ok(())
    }

    /// No connection to a relay made before now is taken
    /// ([`ListenSocket::listens_at`]); one the listener has stays. What
    /// a connection made from now on is to be given with.
    pub(crate) fn stays_away(&self) -> u64 {
        let mut relayed = self.relayed.lock().unwrap();
        relayed.left += 1;
        relayed.left
    }

    /// The endpoint's task waits for something to hear, having last
    /// looked when the listener had come to a relay `seen` times.
    /// `false`: it has come to one since, and the task must look again
    /// rather than wait.
    fn waits(&self, cx: &Context, seen: usize) -> bool {
        let mut reader = self.reader.lock().unwrap();
        if !reader.as_ref().is_some_and(|reader| reader.will_wake(cx.waker())) {
            *reader = Some(cx.waker().clone());
        }
        self.came_to_a_relay.load(Ordering::Acquire) == seen
    }

    /// The listener leaves its relay: every dial through it is over, and
    /// the connection to it comes back, for its place there to be given
    /// up ([`Reached::leave`]).
    pub(crate) fn leaves(&self) -> Option<Reached> {
        let mut relayed = self.relayed.lock().unwrap();
        relayed.left += 1;
        let at = relayed.at.take();
        relayed.lose();
        self.listening.send_replace(false);
        at
    }

    /// Whether the listener has a connection to its relay, now and each
    /// time that changes.
    pub(crate) fn listening(&self) -> watch::Receiver<bool> {
        self.listening.subscribe()
    }

    /// Each time the relay is found not answering, from now on.
    pub(crate) fn unanswered(&self) -> watch::Receiver<u64> {
        self.unanswered.subscribe()
    }

    /// Resolves once a connection to the relay has been found over since
    /// this was last told. One asker at a time; cancel-safe.
    pub(crate) async fn lost(&self) {
        self.lost.notified().await
    }

    /// Whether the listener has a connection to its relay.
    pub(crate) fn is_at_relay(&self) -> bool {
        self.link().is_some()
    }

    /// The connection to the relay, while the listener is at one.
    pub(super) fn link(&self) -> Option<Arc<dyn Link>> {
        self.relayed.lock().unwrap().at.as_ref().map(|at| at.link.clone())
    }

    /// The dial quinn knows as `address`, when that is a stable address
    /// of a dial still here.
    pub(crate) fn arrival(&self, address: SocketAddr) -> Option<Arrival> {
        self.relayed.lock().unwrap().arrivals.at(canonical(address))
    }

    /// Send what quinn addressed to the stable address `to` through the
    /// relay, a packet at a time. One that can't go (its dial is over, the
    /// relay is gone, it is more than a relay carries) is dropped, as a
    /// network drops it.
    fn send_relayed(&self, to: SocketAddr, transmit: &Transmit) {
        let relayed = self.relayed.lock().unwrap();
        let (Some(at), Some(arrival)) = (relayed.at.as_ref(), relayed.arrivals.at(to)) else { return };
        for packet in packets(transmit) {
            if relayed.leaving {
                at.link.send_in_order(arrival.dial, packet);
            } else {
                at.link.send(arrival.dial, packet);
            }
        }
        if let Some(sent) = self.relayed_connections.lock().unwrap().sent.get_mut(&to) {
            *sent += 1;
            self.relayed_sent.notify_waiters();
        }
    }
}

impl Relayed {
    /// A dial arrived at `now`, from `reported` as the relay says. The
    /// dials that brought nothing for too long make way first; if there
    /// are still as many as are kept, this one is hung up.
    fn arrive(&mut self, dial: DialId, reported: SocketAddr, now: Instant, quiet: Quiet) {
        let Some(at) = &self.at else { return };
        for unused in self.arrivals.end_quiet(now, quiet) {
            at.link.hang_up(unused);
        }
        if self.arrivals.arrive(dial, reported, now) == Arrived::TooMany {
            at.link.hang_up(dial);
        }
    }

    /// The connection to the relay is over.
    fn lose(&mut self) {
        self.at = None;
        self.leaving = false;
        self.arrivals.clear();
    }
}

impl AsyncUdpSocket for ListenSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.udp.clone().create_io_poller()
    }

    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        if !is_stable(transmit.destination) {
            return match self.gated.filter().admit_if_held(transmit.src_ip, transmit.destination) {
                Admitted::Send { src_ip } => self.udp.try_send(&Transmit { src_ip, ..*transmit }),
                Admitted::Discard => Ok(()),
            };
        }
        self.send_relayed(canonical(transmit.destination), transmit);
        Ok(())
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let came_to_a_relay = self.came_to_a_relay.load(Ordering::Acquire);
        match self.look(cx, bufs, meta, came_to_a_relay > 0) {
            Err(e) => Poll::Ready(Err(e)),
            Ok(0) => {
                if !self.waits(cx, came_to_a_relay) {
                    cx.waker().wake_by_ref();
                }
                Poll::Pending
            }
            Ok(given) => Poll::Ready(Ok(given)),
        }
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

mod beneath;
mod closing;
mod hearing;
#[cfg(test)]
mod tests;
