//! The relay path (D34): the sockets beneath quinn that
//! reach a machine directly or through a relay, and what this crate asks
//! of a relay to do it.
//!
//! Two machines with no direct path between them each hold a connection
//! to a relay, which passes the packets of the QUIC connection between
//! them. That QUIC connection is the one [`crate::quic`] makes on a
//! direct path, unchanged: the same TLS between the two device keys, the
//! same ALPNs, limits and timers. Only where its packets go differs, and
//! that is decided here, beneath quinn, which sees one **stable address**
//! for each machine it reaches through a relay ([`stable`]) and never
//! learns which path a packet took.
//!
//! - **A listener** ([`crate::quic::Listener`]) has one UDP socket. Its
//!   endpoint sends and receives on it directly, as before, and through
//!   the relay for the stable addresses ([`listening`]). The connection
//!   to the relay itself goes out on that same UDP socket ([`beside`]),
//!   so the address the relay sees this machine at is the one its direct
//!   traffic comes from. [`keeping`]
//!   holds the listener at its relay: it connects, listens for the
//!   listener's key, and comes back when the relay is lost.
//! - **A dialer** ([`crate::quic::Dialer`]) has one place at each relay
//!   it dials through ([`place`]): one UDP socket and one connection to
//!   the relay, shared by every machine dialed there ([`place_socket`]).
//!   Each connection dialed gets a socket of its own that sends and
//!   receives on its machine's dial ([`dialed`]).
//! - **Going direct** ([`direct`]): a connection that came through
//!   the relay finds a direct path when there is one, from that same UDP
//!   socket, and its packets go that way while the path answers: quinn's
//!   stable address for the machine stays, whichever way they go.
//!
//! What speaks to a relay is not here: this crate asks for it through
//! [`Relay`], and `crates/relay-client` (a machine's end of the relay
//! protocol) answers. How a relay is written, and a machine at one, is
//! ([`RelayAddress`], [`KeyAddress`]): the trust store and the pairing
//! exchange carry them. A relay is never trusted for who anyone is: it carries
//! packets, and may say where a dialer came from, which only counts
//! limits.

mod address;
pub(crate) mod arrivals;
mod backoff;
pub(crate) mod beside;
mod connect_failed;
pub(crate) mod connection_ids;
pub(crate) mod dialed;
pub(crate) mod direct;
mod follow;
pub(crate) mod gate;
pub(crate) mod inbox;
pub(crate) mod keeping;
mod key_address;
pub(crate) mod listening;
mod outgoing;
mod packets;
pub(crate) mod place;
mod place_socket;
mod sent_from;
mod sent_to;
pub(crate) mod stable;

use crate::key::{DeviceKey, PublicKey};
use anyhow::Result;
use bytes::Bytes;
use futures_util::future::BoxFuture;
use std::net::SocketAddr;
use std::task::{Context, Poll};
use yori_relay_protocol::pin::Pin;

pub use address::{DEFAULT_PORT, RelayAddress};
pub use connect_failed::{ConnectFailed, Why, Words};
#[cfg(feature = "test-hooks")]
pub use direct::OwnAddresses;
pub use direct::system_networks::{NetworkChanges, SystemNetworks};
pub use direct::{TEST_ADDRESSES_VAR, tell_found_addresses};
pub use keeping::AtRelay;
pub use key_address::KeyAddress;
pub use outgoing::{Outgoing, SendsToward};
#[cfg(feature = "test-hooks")]
pub use place::PlaceSockets;
pub use place::places::RelayPlaces;

/// Where what a machine should know of its relay and its paths is said:
/// a line at a time, in its log.
pub(crate) type Log = std::sync::Arc<dyn Fn(String) + Send + Sync>;

/// A relay, as this crate needs one: somewhere a machine connects to,
/// proving its device key, to be dialed by key or to dial others.
pub trait Relay: Send + Sync {
    /// Its name or address, as messages and logs call it.
    fn host(&self) -> &str;

    /// The port its UDP and TCP are on.
    fn port(&self) -> u16;

    /// How its certificate is checked: relays with one name are one relay
    /// to a dialer only when they are checked alike.
    fn checked(&self) -> Checked;

    /// Connect to it and prove `key`. Its QUIC goes out on `from`'s
    /// endpoint, so it shares that endpoint's UDP socket; where UDP gets no
    /// answer it may go another way ([`Over::Tcp`]), to those of the
    /// relay's addresses `from`'s send rule holds toward alone. The
    /// process's `networks` give the NAT64 a relay written as an IPv4
    /// address is reached through from an IPv6-only network. Why it didn't, as
    /// a case.
    fn connect<'a>(
        &'a self,
        from: &'a Outgoing,
        key: &'a DeviceKey,
        networks: &'a SystemNetworks,
    ) -> BoxFuture<'a, Result<Reached, ConnectFailed>>;
}

/// How a relay's certificate is checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Checked {
    /// Against the system's trusted roots, for its name.
    WebRoots,
    /// Against roots of one's own: the SHA-256 of them all.
    OwnRoots([u8; 32]),
    /// By the key it holds, whatever its name.
    Pinned(Pin),
}

/// A connection to a relay that took this machine's proof of its key.
pub struct Reached {
    pub link: std::sync::Arc<dyn Link>,
    /// What it brings, for one reader. Dropping it ends the connection
    /// with nothing said: the relay keeps its place for a take-over, so a
    /// machine giving its place up says so first ([`Link::leave`]).
    pub events: Box<dyn Events>,
}

impl Reached {
    /// Give the connection's place at the relay up ([`Link::leave`]),
    /// reading what it brings meanwhile and letting it go: a connection
    /// whose events nobody reads holds its own reader up, and that reader
    /// is what says `Leaving`. Then the connection is dropped. Bounded as
    /// [`Link::leave`] is.
    pub(crate) async fn leave(self) {
        let Reached { link, mut events } = self;
        let drained = async { while std::future::poll_fn(|cx| events.poll_next(cx)).await.is_some() {} };
        tokio::select! {
            () = link.leave() => {}
            () = drained => {}
        }
    }
}

/// One dial on one connection to a relay: what a packet belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DialId(pub u32);

/// What is asked of a connection to a relay.
pub trait Link: Send + Sync {
    /// Receive the dials made to this machine's key: each comes as
    /// [`Event::Arrived`]. Refused, saying why, while another connection
    /// listens for the key.
    fn listen(&self) -> BoxFuture<'_, Result<(), String>>;

    /// Reach whoever listens at this relay for the key `to`. Packets pass
    /// on the dial that comes back until [`Event::Ended`] names it or
    /// this end hangs up.
    fn dial(&self, to: PublicKey) -> BoxFuture<'_, Result<DialId, NotDialed>>;

    /// Send one packet on `dial`, without waiting. `false`: it was
    /// dropped, as a network drops a packet.
    fn send(&self, dial: DialId, packet: &[u8]) -> bool;

    /// Send one packet on `dial` so it isn't lost on the way and the relay
    /// reads it before a `Leaving` said after it ([`Link::leave`]), without
    /// waiting: for what a listener sends as it leaves its relay. `false`:
    /// it was dropped.
    fn send_in_order(&self, dial: DialId, packet: &[u8]) -> bool;

    /// This end is done with `dial`.
    fn hang_up(&self, dial: DialId);

    /// End the transport connection that reaches the relay now at once,
    /// if it went out from the endpoint bound at `from`: nothing more of it
    /// leaves, over TCP but one reset. The connection goes on,
    /// waiting for a take-over from elsewhere. `false`: it went out from
    /// elsewhere, and goes on.
    fn cut_from(&self, from: SocketAddr) -> bool;

    /// This machine's address as the relay sees it on the transport
    /// connection that holds its place, kept current; `None` while a
    /// take-over is under way, when what was said is the old transport's.
    fn public_address(&self) -> Option<SocketAddr>;

    /// What the connection goes over.
    fn over(&self) -> Over;

    /// Where the transport connection that reaches the relay now goes out
    /// from, where that can be asked of it: over TCP its socket's own
    /// address; over UDP `None`, its datagrams saying where they come to.
    fn local_address(&self) -> Option<SocketAddr>;

    /// Where the relay is reached now: over UDP the address its
    /// connection was proved to, over TCP its stream's other end.
    fn relay_address(&self) -> Option<SocketAddr>;

    /// Until when the relay keeps the connection's place should this
    /// machine say nothing more: when it last heard the relay, plus the
    /// grace the relay's `Proved` told (the place's
    /// deadline). A take-over has to be proved by then.
    fn kept_until(&self) -> tokio::time::Instant;

    /// Reach the relay again from where this machine is now, on the same
    /// endpoint, and take this connection's place there over: its listening and
    /// dials go on, and its holders notice nothing. For a machine whose own
    /// addresses changed, since the relay never follows a connection to another
    /// address.
    fn take_over(&self) -> BoxFuture<'_, Result<(), TakeOver>>;

    /// [`Link::take_over`], on a connection out of `from` (a new socket's)
    /// in place of the one it went out on: what a dialer's place does on
    /// each new network, so nothing it sends there shares a port with what
    /// it sent before.
    fn take_over_from<'a>(&'a self, from: &'a Outgoing) -> BoxFuture<'a, Result<(), TakeOver>>;

    /// This machine gives the connection's place at the relay up: the
    /// relay is told so, and forgets the place at once rather than keep it
    /// for a take-over; then the connection is over, its events ending.
    /// A take-over under way is waited for first. Resolves once the relay
    /// has read it, or within a bound at most (a take-over's own, and a
    /// short wait). Nothing is said while no transport connection holds
    /// the place, and the relay then keeps it for its grace. Its events
    /// are to be read meanwhile ([`Reached::leave`]).
    fn leave(&self) -> BoxFuture<'_, ()>;

    /// The room left, in bytes, for packets waiting on this machine to go
    /// out on the transport connection that reaches the relay now, where
    /// it can tell: QUIC's datagrams waiting for its congestion window.
    /// Less room than with nothing waiting is a queue on this machine's
    /// own connection to the relay, which every connection through it
    /// waits in. `None`: it can't tell (over TCP, or never asked to).
    fn datagram_room(&self) -> Option<usize> {
        None
    }
}

/// Why a connection to a relay wasn't taken over, in words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TakeOver {
    /// The relay couldn't be reached from here: the connection is as it
    /// was, and trying again later may work.
    Unreached(String),
    /// Its place at the relay is gone, and so is the connection.
    Gone(String),
    /// This machine has no socket to reach the relay from where it is now
    /// (one couldn't be bound): the connection is as it was, and a socket
    /// is asked for again shortly, the relay's own patience being short.
    NoSocket(String),
}

/// What a connection to a relay goes over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    /// QUIC on the endpoint it was given: the address the relay sees is
    /// that endpoint's UDP socket's.
    Udp,
    /// TLS over TCP, where the relay's UDP gave no answer: the address
    /// the relay sees says nothing of this machine's UDP.
    Tcp,
}

/// Why a relay opened no dial to a key, in words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotDialed {
    /// The machine isn't there: nobody listens at the relay for its key,
    /// or whoever does didn't answer. As a machine that is off.
    NotThere(String),
    /// The machine has more dials waiting than it takes: later may work.
    Busy(String),
    /// Anything else: the relay's own limits, or its connection is over.
    Failed(String),
}

/// What a connection to a relay brings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A packet from the other end of `dial`.
    Packet { dial: DialId, packet: Bytes },
    /// To a listener: a new dial, from `address` as the relay saw it. A relay
    /// may say anything here: it counts limits, and never decides who someone
    /// is.
    Arrived { dial: DialId, address: SocketAddr },
    /// The other end of `dial` is done with it, or gone.
    Ended { dial: DialId },
    /// The relay holds this key's packets back: it is past its limits
    /// there.
    Limiting,
    /// The relay isn't answering: said
    /// once until it is heard again, never while a take-over is under way
    /// or just proved. The connection may be taken over.
    Unanswered,
}

/// A connection's events, in the order they came.
pub trait Events: Send {
    /// The next event; `None` once the connection is over.
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<Event>>;
}
