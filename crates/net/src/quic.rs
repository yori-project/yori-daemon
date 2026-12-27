//! The QUIC transport between machines (D22): quinn with
//! rustls, dialed by device key over raw-public-key TLS ([`crate::tls`]),
//! on a direct path or through a relay ([`crate::relay`]).
//!
//! - **Accepting** ([`Listener`]): one UDP socket, the ALPNs a daemon
//!   offers (the client protocol's, pairing's and moving's, each in every
//!   major it speaks, and `yori-majors`), and fixed limits:
//!   at most [`HANDSHAKES`] handshakes in progress and
//!   [`HANDSHAKES_PER_ADDRESS`] from one address, past [`RETRY_PAST`] the
//!   dialer must first prove its address (QUIC's Retry), each handshake
//!   [`handshake_time`] at most; then at most [`PER_KEY`] connections per
//!   key and [`CONNECTIONS`] in all. What arrives is a [`Connection`] whose
//!   peer's key TLS proved, for the daemon to decide by: this module
//!   decides nothing about who may do what.
//! - **Dialing** ([`Dialer`]): a key at addresses. Every address is
//!   tried, IPv6 first and each next one [`STAGGER`] later; the first
//!   handshake that proves the right key wins, and an address answering
//!   with another key is refused, saying so. An address whose machine
//!   says nothing listens there (ICMP "port unreachable") is given up on
//!   at once, where the OS passes that on (Linux). A connection whose machine
//!   says so later only tells whoever holds it ([`Path::said_not_listening`]):
//!   the answer isn't authenticated, so it is a hint and never ends a
//!   connection whose peer TLS proved. Its holder dials again to find out, and
//!   ends it if that is true ([`Path::end_not_running`],
//!   [`Ended::NotRunning`]). Elsewhere, and whenever the network is cut, the
//!   handshake's time and the idle timeout decide.
//! - **On each connection** exactly one bidirectional stream, opened by the
//!   dialer, carrying the framing the Unix socket carries, so the daemon
//!   serves it unchanged; no other streams, no datagrams but [`crate::relay::direct`]'s.
//!   Keepalive and the idle timeout are [`Timers`]. No 0-RTT and no
//!   resumption. Congestion control is quinn's (CUBIC), except that
//!   once the other end is heard again after [`not_answering`] of silence
//!   what waits goes at once ([`Path::send_again`], and [`Reopening`] on
//!   its own at the end that polls nothing), and that while nothing is
//!   heard for that long a packet at a time may go past a full window
//!   ([`Path::probe`]). A forward connection's congestion control yields
//!   instead ([`Yields`]): it keeps the queue it adds at the bottleneck
//!   near [`YIELDING_TARGET`], so a forward never fills a buffer a
//!   keystroke waits in.
//!
//! Nothing here maps ports or publishes an address: a connection uses exactly
//! the address it dialed, or the relay it was dialed through ([`Dialer::dial_through`],
//! [`Listener::relay`]) and a direct path an address told through it leads to,
//! so the harness's shim can sit between two machines by being the
//! address one is given for the other. Both ends' sockets, and the addresses they
//! tell, can be given from outside ([`Listener::on`], [`Dialer::binding`], [`Dialer::telling`]).

pub use crate::platform::icmp::NotListening;
use anyhow::{Context as _, Result};
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::Duration;

pub use ended::Ended;
pub use stream::{RecvStream, SendStream};

mod accepting;
mod alpn;
mod answered;
mod arriving;
mod connection;
mod dial_error;
mod dial_on;
mod dialer;
pub(crate) mod ended;
pub mod forward;
pub(crate) mod going_direct;
mod hearing;
mod listen;
mod listener;
mod majors;
pub mod mic;
mod movable;
pub(crate) mod moving;
mod path;
mod race;
mod receive_window;
mod remote;
mod reopen;
mod reopening;
mod restarted;
mod said;
mod slot;
mod stream;
mod through;
mod unreached;
mod via;
mod yielding;

use accepting::{Counts, accept};
pub use alpn::{
    ALPN, ALPN_1, ALPN_FORWARD_1, ALPN_MAJORS, ALPN_MIC_1, ALPN_MOVABLE, ALPN_MOVABLE_1, ALPN_MOVE, ALPN_MOVE_1,
    ALPN_PAIR, ALPN_PAIR_1, Alpn,
};
use alpn::{agreed_to_move, alpn_of};
pub use connection::{Closer, Connection};
use connection::{Told, Watching, peer_key};
pub use dial_error::DialError;
use dial_error::{How, NOT_LISTENING, Tried};
use dialer::Wanted;
pub use dialer::{Binder, Dialer, bind_for};
pub use hearing::Hearing;
pub use listener::{Listener, ListenerCloser};
#[cfg(feature = "test-hooks")]
pub use moving::trying::{Carrier, SwitchHold, Ticket};
pub use path::Path;
use path::canonical;
pub use remote::{Remote, Source};
use reopen::Reopen;
use reopening::{Asks, Reopening, Reopens, frames_in, looking, probes_when_asked};
pub use said::Said;
use slot::Slot;
pub use through::Through;
pub use via::Via;
pub use yielding::{YIELDING_TARGET, Yields};

/// The UDP port every machine listens on unless its `config.toml` says
/// otherwise, so a machine can be dialed by host name
/// alone. Whether IANA has it registered is still to be checked.
pub const PORT: u16 = 4710;

/// The most handshakes in progress at once.
pub const HANDSHAKES: usize = 32;
/// The most handshakes in progress from one address.
pub const HANDSHAKES_PER_ADDRESS: usize = 4;
/// Past this many handshakes in progress, a dialer must first prove its
/// address (QUIC's Retry).
pub const RETRY_PAST: usize = 8;
/// The most connections one key may have open to a machine.
pub const PER_KEY: usize = 8;
/// The most connections on `yori` a machine has open over the network.
pub const CONNECTIONS: usize = 64;
/// The most `yori-mic/1` connections one key may have open to a machine,
/// counted apart from [`PER_KEY`] so mic connections never starve sessions.
pub const MIC_PER_KEY: usize = 2;
/// The most `yori-mic/1` connections a machine has open in all.
pub const MIC_CONNECTIONS: usize = 32;
/// QUIC datagram receive/send buffer size (64 KiB): carries `yori-mic/1`
/// voice datagrams and direct-path address probes; non-mic ALPNs drop
/// unexpected datagrams at this cap.
pub const DATAGRAM_BUFFER: usize = 64 << 10;
/// The most connections on `yori-pair` (pairing, joining with a key code)
/// a machine has open at once: counted apart from [`CONNECTIONS`], so
/// strangers dialing `yori-pair` never take a place a trusted key needs.
pub const PAIR_CONNECTIONS: usize = 8;
/// The most connections on `yori-majors` a machine has open at once:
/// counted apart from every other, so strangers asking which majors it
/// speaks never take a place pairing needs. Each is open until its one
/// frame is acknowledged, at most a handshake's time.
pub const MAJORS_CONNECTIONS: usize = 8;
/// The most of those from one address, so one stranger can't take them all.
pub const MAJORS_PER_ADDRESS: usize = 2;
/// Receive windows: per stream, and per connection; and the send window.
/// A dialer's on the client protocol; a forward connection's are
/// [`forward`]'s, and so is every accepting end's per stream.
pub const STREAM_WINDOW: u32 = 4 << 20;
pub const CONNECTION_WINDOW: u32 = 8 << 20;
pub const SEND_WINDOW: u64 = 8 << 20;

/// An accepting end's receive window per connection, until a forward
/// connection's machine end lets the forwards in
/// ([`Connection::let_forwards_in`]): one stream's. Its window per stream
/// is the forward connection's, set before its handshake names what it
/// carries, so this holds the one stream of a connection on the client
/// protocol, pairing or `yori-majors`, a stranger's included, to what a
/// dialer's stream holds ([`STREAM_WINDOW`]).
pub const ACCEPTED_WINDOW: u32 = STREAM_WINDOW;

/// How long after one address the next is tried.
pub const STAGGER: Duration = Duration::from_millis(250);

/// The close code of a connection refused, with the reason in its text.
pub(crate) const REFUSED: u32 = 1;

/// The close code of a connection turned away for now (a limit was
/// reached), with the reason in its text: dialing again later may work.
pub(crate) const BUSY: u32 = 2;

/// The close code of a connection whose machine's daemon is restarting
/// (protocol 31): another daemon listens
/// there in a moment, so the dialer dials again and says "connecting…",
/// never "offline", meanwhile. No text. A peer older than this reads it
/// as any close with nothing to say.
pub(crate) const RESTARTING: u32 = 3;

/// Closed because its stream carried what no stream of a moving connection
/// does: the reason says what, and the
/// other end is lost ([`Ended::Lost`]).
pub(crate) const BROKEN: u32 = 4;

/// How many arrived connections wait for the daemon to take them.
const ARRIVING: usize = 16;

/// The longest close reason sent: it must fit in one packet.
const MAX_REASON: usize = 400;

/// Keepalive and the idle timeout: the only timers an idle
/// connection has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timers {
    pub idle_timeout: Duration,
    pub keepalive: Duration,
}

impl Default for Timers {
    /// The table's ([`yori_proto::timers`]): 30 s and 5 s.
    fn default() -> Timers {
        let t = yori_proto::timers::get();
        Timers { idle_timeout: t.idle_timeout, keepalive: t.keepalive }
    }
}

/// The transport both ends use: one bidirectional stream (the dialer's),
/// on the dialer's end one unidirectional stream too (the listener's
/// majors frame, on a connection settled on `yori-majors`, which no other
/// connection opens), nothing else, and bounded windows. A forward
/// connection widens it ([`forward`]).
///
/// `reopens` builds its controllers: on the accepting end, with what they
/// ask for a probe through ([`Asks`]), one for each connection, so its
/// transport is made for each too. An accepting end's window for each
/// stream is set before its handshake names what the connection carries,
/// so it is the forward connection's for every connection, and the
/// connection's window holds the one stream of any other to a stream's
/// ([`ACCEPTED_WINDOW`]). For the
/// same reason every connection asks the other end to acknowledge each
/// packet at once ([`acknowledging_at_once`]), which a forward
/// connection's controller needs.
fn transport(timers: Timers, accepting: bool, reopens: Reopens) -> Result<quinn::TransportConfig> {
    let mut t = quinn::TransportConfig::default();
    let idle = quinn::IdleTimeout::try_from(timers.idle_timeout).context("the idle timeout is too long")?;
    let (stream_window, window) =
        if accepting { (forward::STREAM_WINDOW, ACCEPTED_WINDOW) } else { (STREAM_WINDOW, CONNECTION_WINDOW) };
    t.max_idle_timeout(Some(idle))
        .keep_alive_interval(Some(timers.keepalive))
        .max_concurrent_bidi_streams(quinn::VarInt::from_u32(u32::from(accepting)))
        .max_concurrent_uni_streams(quinn::VarInt::from_u32(u32::from(!accepting)))
        .stream_receive_window(quinn::VarInt::from_u32(stream_window))
        .receive_window(quinn::VarInt::from_u32(window))
        .send_window(SEND_WINDOW)
        // The accepting end advertises datagrams before the TLS ALPN is known so
        // direct `yori-mic/1` connections can send voice datagrams; non-moving
        // client connections advertise none.
        .datagram_receive_buffer_size(accepting.then_some(DATAGRAM_BUFFER))
        .datagram_send_buffer_size(DATAGRAM_BUFFER)
        .congestion_controller_factory(Arc::new(reopens))
        .ack_frequency_config(Some(acknowledging_at_once()));
    Ok(t)
}

/// Asking the other end, with QUIC's acknowledgement frequency extension
/// (which quinn speaks, and advertises, at both ends), to acknowledge every
/// packet as it comes. By default an end waits up to 25 ms for a second
/// packet before it acknowledges the first; a forward connection's
/// controller ([`Yields`]) reads the round trips that wait lengthens as a
/// queue, and through a relay carried less, and less evenly, without it
/// (gate M8f, Open during build row 2). It costs the other way an
/// acknowledgement for each packet rather than each second one: some 2% of
/// the bytes that come during bulk output. An older peer acknowledges as
/// asked.
fn acknowledging_at_once() -> quinn::AckFrequencyConfig {
    let mut acknowledging = quinn::AckFrequencyConfig::default();
    acknowledging.ack_eliciting_threshold(quinn::VarInt::from_u32(0));
    acknowledging
}

/// After an outage, how many bytes past its congestion window a
/// connection may send once its machine is heard again
/// ([`Path::send_again`]): the keys a client may have passed to it
/// while the machine wasn't answering ([`BLIND_KEYS`]), twice over for
/// their framing and what is typed after.
pub const REOPEN_BYTES: u64 = 2 * BLIND_KEYS as u64;

/// The most time the bytes of [`REOPEN_BYTES`] are allowed for: after it
/// the congestion window alone decides again, even if fewer were acked.
pub const REOPEN_FOR: Duration = Duration::from_secs(5);

/// How long a connection may hear nothing at all from the other end
/// (not even a keepalive, every [`Timers::keepalive`]) before its machine
/// counts as **not answering**: before the idle timeout
/// ends it, so a client can say so, and bound what it sends meanwhile. 10 s
/// ([`yori_proto::timers`]).
pub fn not_answering() -> Duration {
    yori_proto::timers::get().not_answering
}

/// How long a handshake may take: 10 s ([`yori_proto::timers`]).
pub fn handshake_time() -> Duration {
    yori_proto::timers::get().handshake_time
}

/// The most keys a client passes to one terminal's connection while its
/// machine is not answering, from when it stopped: the rest
/// are refused, and the person told ("not connected: keys not sent").
pub const BLIND_KEYS: usize = 64 << 10;

/// How often, at most, [`Hearing`] is meant to be asked: half a
/// keepalive (a peer sends one every 5 s), so [`not_answering`] is said
/// within this of being reached, and an idle connection's client wakes
/// about twice in 5 s rather than four times a second (10 to 12.5 s). 2.5 s
/// ([`yori_proto::timers`]).
pub fn hearing_every() -> Duration {
    yori_proto::timers::get().hearing_every
}

/// A UDP socket bound to `addr`: dual-stack (IPv4 mapped) when it is `[::]`.
pub fn udp(addr: SocketAddr) -> std::io::Result<UdpSocket> {
    let socket = socket2::Socket::new(socket2::Domain::for_address(addr), socket2::Type::DGRAM, None)?;
    if addr.is_ipv6() {
        socket.set_only_v6(!addr.ip().is_unspecified())?;
    }
    socket.bind(&addr.into())?;
    Ok(socket.into())
}

#[cfg(test)]
mod tests;
