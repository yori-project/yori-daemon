//! Dialing a machine through a relay as well as directly: one more attempt in a
//! dial's race, whose handshake is the same one, between the same two device
//! keys, with its packets passed by the relay. What the relay is trusted with
//! is nothing: the key the other end proves in that handshake decides, as on a
//! direct path.

use super::answered::Answered;
use super::dial_on::{Handshake, dial_on};
use super::forward::Carries;
use super::moving::handover::{Redial, token_of};
use super::moving::session::{Held, Session, Underlying};
use super::race::Attempt;
use super::via::Relayed;
use super::{Alpn, Connection, DialError, Dialer, How, Remote, Reopens, Timers, Told, Tried, Via, Wanted, transport};
use crate::key::PublicKey;
use crate::relay::dialed::{DialHeard, DialSocket};
use crate::relay::direct::probe::End;
use crate::relay::direct::upkeep::{self, Placed};
use crate::relay::place::places::RelayPlaces;
use crate::relay::place::{Place, PlaceFailed};
use crate::relay::{ConnectFailed, NotDialed, Relay};
use crate::tls::Expect;
use anyhow::Result;
use std::sync::Arc;
use tokio::time::Instant;
use yori_relay_protocol::frame::MAX_PACKET;

/// Where a machine is reached through a relay: the relay it listens at,
/// and the key it listens there for.
#[derive(Clone)]
pub struct Through {
    pub relay: Arc<dyn Relay>,
    /// The machine's whole key: a relay finds a machine by nothing less.
    pub key: PublicKey,
}

impl Through {
    /// The machine it reaches, as a dial names it before the machine has
    /// said its own name: by its key, never by where it is, which a dial
    /// says beside the name (`can't reach the machine with key 4f2c…a91e
    /// at the relay relay.example.org (…)`).
    pub fn machine_by_key(&self) -> String {
        format!("the machine with key {}", self.key.fingerprint().short())
    }
}

/// An attempt through a relay that gave no connection.
enum Unreached {
    /// The relay wasn't reached, and why.
    Relay(ConnectFailed),
    /// It got as far as the machine, or no farther than this one, and
    /// failed: the key that answered, if one did, in words, and how.
    Machine { answered: Option<PublicKey>, why: String, how: How },
}

impl Unreached {
    fn failed(why: impl Into<String>) -> Unreached {
        Unreached::Machine { answered: None, why: why.into(), how: How::Other }
    }
}

/// How many bytes of the other end's datagrams a relayed or moving
/// connection keeps unread: sized for `yori-mic/1` voice datagrams (64 KiB)
/// as well as direct-path address probes.
const DATAGRAMS: usize = super::DATAGRAM_BUFFER;

/// `transport`, taking the datagrams that tell addresses.
pub(super) fn with_datagrams(mut transport: quinn::TransportConfig) -> quinn::TransportConfig {
    transport.datagram_receive_buffer_size(Some(DATAGRAMS)).datagram_send_buffer_size(DATAGRAMS);
    transport
}

/// The transport of a connection dialed straight to a machine as the one
/// before it moved there: [`transport`],
/// with the datagrams that tell addresses, and quinn's own search for the
/// largest packets the path carries, from 1200 up: it never goes through
/// a relay, which carries no more.
pub(crate) fn straight_transport(timers: Timers) -> Result<quinn::TransportConfig> {
    Ok(with_datagrams(transport(timers, false, Reopens::default())?))
}

/// The transport of a connection that a relay carries: [`transport`],
/// with every packet at most [`MAX_PACKET`] for good. A connection starts
/// at that size, and never looks for a path that carries more, so it
/// sends nothing a relay would drop; it keeps to the relay for life (one
/// that goes direct is another connection, [`straight_transport`]). It
/// takes the datagrams its two ends tell each other their addresses in,
/// to go direct ([`crate::relay::direct`]).
pub(super) fn relayed_transport(timers: Timers, accepting: bool, reopens: Reopens) -> Result<quinn::TransportConfig> {
    let mut transport = with_datagrams(transport(timers, accepting, reopens)?);
    let most = u16::try_from(MAX_PACKET)?;
    transport.initial_mtu(most).min_mtu(most).mtu_discovery_config(None);
    Ok(transport)
}

impl Dialer {
    /// Tests: tell the machines dialed through a relay the addresses
    /// `own` gives, so they can go direct.
    #[cfg(feature = "test-hooks")]
    pub fn telling(mut self, own: crate::relay::OwnAddresses) -> Dialer {
        self.telling = own;
        self
    }

    /// Tests: reach relays from the sockets `sockets` makes (a test
    /// network's, whose addresses come and go), in place of the ones
    /// [`Dialer::binding`] binds.
    #[cfg(feature = "test-hooks")]
    pub fn placing(mut self, sockets: crate::relay::PlaceSockets) -> Dialer {
        self.place_sockets = sockets;
        self
    }

    /// Dial through the places `places` keeps at relays: the process's
    /// own, which every dialer it makes shares, one for each relay and key;
    /// and where they say what this machine
    /// should know, and hear what the system says of its networks, as
    /// they were made to. Without, a dialer keeps places of its own that
    /// say nothing and look every `direct_addresses_every`.
    pub fn placed(mut self, places: RelayPlaces) -> Dialer {
        self.places = places;
        self
    }

    /// Tests: how many dials are open at this dialer's places at relays,
    /// all told.
    #[cfg(feature = "test-hooks")]
    pub async fn relay_dials(&self) -> usize {
        self.places.places().open_dials().await
    }

    /// Dial `name` at `addresses` (as [`Dialer::dial`]) and through its
    /// relay, all at once, expecting the key it listens there for: the
    /// first path whose handshake finishes is the connection
    /// ([`Connection::via`] says which). On the client protocol, one dialed
    /// straight can move as one through the relay can, where the machine
    /// agrees.
    pub async fn dial_through(
        &self,
        name: &str,
        addresses: &[String],
        through: &Through,
        alpn: &[u8],
    ) -> std::result::Result<Connection, DialError> {
        let relayed: Attempt<'_> = Box::pin(self.try_through(name, through, alpn));
        let alpns = self.offers_movable(&alpn);
        let wanted = Wanted { expect: Expect::Key(through.key), alpns, carries: Carries::of(alpn) };
        let conn = self.dial_racing(name, addresses, Some(relayed), wanted).await?;
        Ok(self.kept_moving(conn, through))
    }

    async fn try_through(&self, name: &str, through: &Through, alpn: &[u8]) -> Tried {
        let host = through.relay.host();
        match self.connect_through(through, alpn).await {
            Ok(conn) => Tried::Connected(conn),
            Err(Unreached::Machine { answered: Some(other), .. }) if other != through.key => Tried::Other(format!(
                "the relay {host} passed this dial to a machine with key {}, not to {name}",
                other.fingerprint().short()
            )),
            Err(Unreached::Machine { why, how, .. }) => Tried::Failed { how, why: format!("the relay {host} ({why})") },
            Err(Unreached::Relay(failed)) => Tried::RelayUnreached(failed),
        }
    }

    /// One handshake with the machine through its relay, the place at the
    /// relay, the dial and the handshake within one [`Dialer::patience`].
    async fn connect_through(&self, through: &Through, alpn: &[u8]) -> std::result::Result<Connection, Unreached> {
        let by = Instant::now() + self.patience;
        let Ok(socket) = tokio::time::timeout_at(by, self.dial_at_relay(through)).await else {
            return Err(Unreached::failed("no answer from the relay"));
        };
        let socket = socket?;
        let (stable, place, dial) = (socket.stable(), socket.place(), socket.heard());
        let carries = Carries::of(alpn);
        let transport = relayed_transport(self.timers, false, carries.reopens())
            .map_err(|e| Unreached::failed(format!("{e:#}")))?;
        let transport = self.controlled(carries.shape(transport));
        let endpoint = super::going_direct::endpoint_config();
        let alpns = self.offers(&alpn);
        let how = Handshake { key: &self.key, expect: Expect::Key(through.key), alpns, transport, endpoint, by };
        let (endpoint, Answered { conn, peer, alpn }) = dial_on(Arc::new(socket), stable, how)
            .await
            .map_err(|(answered, why)| Unreached::Machine { answered, how: How::of(&why), why })?;
        let redial =
            Redial { key: self.key.clone(), timers: self.timers, place: place.clone(), through: through.clone() };
        Ok(Dialed { conn, peer, alpn, endpoint, place, dial, redial, carries }.connection())
    }

    /// A socket on the machine's dial at its relay: at this dialer's
    /// place there, taken now if it has none.
    async fn dial_at_relay(&self, through: &Through) -> std::result::Result<DialSocket, Unreached> {
        let at = self.places.places().at(&through.relay, &self.key, &self.place_sockets, &self.telling).await;
        let place = at.map_err(|failed| match failed {
            PlaceFailed::Unreached(failed) => Unreached::Relay(failed),
            PlaceFailed::Other(why) => Unreached::failed(why),
        })?;
        place.dial(through.key).await.map_err(|not_dialed| match not_dialed {
            // As a machine that is off: nothing answers for it.
            NotDialed::NotThere(why) => Unreached::Machine { answered: None, why, how: How::Silent },
            NotDialed::Busy(why) => Unreached::Machine { answered: None, why, how: How::Busy },
            NotDialed::Failed(why) => Unreached::failed(why),
        })
    }
}

/// A connection dialed through a relay, its handshake done.
struct Dialed {
    conn: quinn::Connection,
    peer: PublicKey,
    alpn: Alpn,
    endpoint: quinn::Endpoint,
    place: Arc<Place>,
    /// The dial beneath it at the relay.
    dial: DialHeard,
    redial: Redial,
    carries: Carries,
}

impl Dialed {
    /// The connection: on the client protocol, one that can move from
    /// path to path, kept on its best one, its endpoint held with the
    /// underlying connection that carries it; a pairing stays on the
    /// relay, and holds its endpoint itself.
    fn connection(self) -> Connection {
        let Dialed { conn, peer, alpn, endpoint, place, dial, redial, carries } = self;
        let remote = Remote::Relayed { reported: None };
        let started = match alpn {
            Alpn::Yori(major) => token_of(&conn).map(|token| (token, major)),
            _ => None,
        };
        let (session, endpoint) = match started {
            Some((token, major)) => {
                let held = Held::dialed(endpoint, Some(dial));
                let first = Underlying { conn: conn.clone(), via: Via::Relayed, held };
                (Some(Session::new(token, peer, major, first)), None)
            }
            None => (None, Some(endpoint)),
        };
        let upkeep =
            session.as_ref().and_then(|session| upkeep::keep(session.clone(), place, End::Dialer, Some(redial)));
        let relayed = Some(Relayed { remote, _closing: None });
        let told = Arc::new(Told { relayed, session, ..Told::new(carries.receive_window()) });
        Connection {
            inner: conn,
            peer,
            alpn,
            _slot: None,
            _endpoint: endpoint,
            told,
            _listening: None,
            _probing: None,
            placed: upkeep.map(|upkeep| Box::new(Placed::Kept { _upkeep: upkeep })),
        }
    }
}
