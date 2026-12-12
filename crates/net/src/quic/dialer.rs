//! Dialing other machines as the holder of one key.

use super::alpn::majors_offered;
use super::answered::answered;
use super::forward::Carries;
use super::majors;
use super::movable::dialed_straight;
use super::race::{self, Attempt};
use super::unreached;
use super::{
    Alpn, Connection, DialError, How, NOT_LISTENING, NotListening, PORT, Timers, Tried, handshake_time, transport, udp,
};
use crate::key::{DeviceKey, PublicKey};
use crate::tls::{self, Expect};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::Duration;

/// Makes the UDP socket a dial goes out on, for the address it dials.
/// `[::]` (any IPv6 address) asks for one that reaches IPv4 too: a relay
/// whose name has an address of each kind is tried at both from one
/// socket.
pub type Binder = Arc<dyn Fn(SocketAddr) -> std::io::Result<UdpSocket> + Send + Sync>;

/// The socket a dial to `to` goes out on by default: on loopback for a
/// loopback address (so a dial on one host never binds anything else), on
/// any address of its family otherwise (of both, for any IPv6 address:
/// [`udp`]), on a port the OS picks.
pub fn bind_for(to: SocketAddr) -> std::io::Result<UdpSocket> {
    let ip: IpAddr = match (to.ip().is_loopback(), to.is_ipv4()) {
        (true, true) => Ipv4Addr::LOCALHOST.into(),
        (true, false) => Ipv6Addr::LOCALHOST.into(),
        (false, true) => Ipv4Addr::UNSPECIFIED.into(),
        (false, false) => Ipv6Addr::UNSPECIFIED.into(),
    };
    udp(SocketAddr::new(ip, 0))
}

/// Dials other machines as the holder of one key.
#[derive(Clone)]
pub struct Dialer {
    pub(super) key: DeviceKey,
    pub(super) timers: Timers,
    bind: Binder,
    /// What makes the socket of each place at a relay: `bind`'s.
    pub(super) place_sockets: crate::relay::place::PlaceSockets,
    /// How long one handshake may take.
    pub(super) patience: Duration,
    /// Its places at the relays it dials through ([`Dialer::dial_through`]).
    pub(super) places: crate::relay::place::places::RelayPlaces,
    /// The addresses its connections through a relay tell, to go direct.
    pub(super) telling: crate::relay::direct::OwnAddresses,
    /// Tests: what each dial offers in place of its purpose's names
    /// ([`Dialer::offering`], [`Dialer::offering_legacy`]), and what one
    /// whose connection can move offers.
    pub(super) offering: Option<&'static [&'static [u8]]>,
    pub(super) offering_movable: Option<&'static [&'static [u8]]>,
    /// Tests: the connections it dials yield as a forward connection's
    /// do ([`Dialer::yielding`]).
    pub(super) yields: Option<super::Yields>,
}

/// What a dial wants of the other end: whose key, and which protocols,
/// the one it prefers first.
#[derive(Clone, Copy)]
pub(super) struct Wanted<'a> {
    pub(super) expect: Expect,
    pub(super) alpns: &'a [&'a [u8]],
    /// What the connection is to carry, which shapes its transport.
    pub(super) carries: Carries,
}

impl std::fmt::Debug for Dialer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Dialer({:?})", self.key)
    }
}

impl Dialer {
    pub fn new(key: DeviceKey, timers: Timers) -> Dialer {
        let telling = crate::relay::direct::OwnAddresses::of_this_process();
        let (bind, places, patience): (Binder, _, _) = (Arc::new(bind_for), Default::default(), handshake_time());
        let place_sockets = crate::relay::place::place_sockets();
        let (offering, offering_movable, yields) = (None, None, None);
        Dialer { key, timers, bind, place_sockets, patience, places, telling, offering, offering_movable, yields }
    }

    /// Tests: every dial offers `names` alone, whatever it is for, as a
    /// dialer of another release does (`yori-pair` alone: 0.1.1's).
    #[cfg(feature = "test-hooks")]
    pub fn offering(mut self, names: &'static [&'static [u8]]) -> Dialer {
        (self.offering, self.offering_movable) = (Some(names), Some(names));
        self
    }

    /// Tests: every dial offers the client protocol's legacy names alone,
    /// as 0.1.1's dialer does: `yori`, and `yori-movable` first where the
    /// connection can move.
    #[cfg(feature = "test-hooks")]
    pub fn offering_legacy(mut self) -> Dialer {
        const STRAIGHT: &[&[u8]] = &[super::ALPN];
        const MOVABLE: &[&[u8]] = &[super::ALPN_MOVABLE, super::ALPN];
        (self.offering, self.offering_movable) = (Some(STRAIGHT), Some(MOVABLE));
        self
    }

    /// Tests: every connection it dials yields as a forward connection
    /// does, under `yields` ([`super::Yields::onto`]), in place of the
    /// daemon's usual congestion control: to measure what a forward does
    /// beside a terminal.
    #[cfg(feature = "test-hooks")]
    pub fn yielding(mut self, yields: super::Yields) -> Dialer {
        self.yields = Some(yields);
        self
    }

    /// `transport`, yielding where a test said so ([`Dialer::yielding`]).
    pub(super) fn controlled(&self, mut transport: quinn::TransportConfig) -> quinn::TransportConfig {
        if let Some(yields) = self.yields {
            yields.onto(&mut transport);
        }
        transport
    }

    /// Give each handshake at most `patience` (tests: an address nobody
    /// answers on is given up on sooner).
    pub fn patience(mut self, patience: Duration) -> Dialer {
        self.patience = patience;
        self
    }

    /// Dial direct out of sockets `bind` makes (the harness, tests).
    pub fn binding(mut self, bind: Binder) -> Dialer {
        self.bind = bind;
        self
    }

    /// This home's key, as other machines know it.
    pub fn public(&self) -> PublicKey {
        self.key.public()
    }

    /// Dial `name` (how messages call it) at `addresses` (`host`,
    /// `host:port`, an IP address with or without a port; host names
    /// resolved now), expecting `expect` at the other end, for `alpn`.
    pub async fn dial(
        &self,
        name: &str,
        addresses: &[String],
        expect: Expect,
        alpn: &[u8],
    ) -> std::result::Result<Connection, DialError> {
        let alpns = self.offers(&alpn);
        self.dial_racing(name, addresses, None, Wanted { expect, alpns, carries: Carries::of(alpn) }).await
    }

    /// Dial `name` at `addresses` and by `at_once`, an attempt by another
    /// path, if there is one: all in one race ([`race`]).
    pub(super) async fn dial_racing<'a>(
        &'a self,
        name: &'a str,
        addresses: &[String],
        at_once: Option<Attempt<'a>>,
        wanted: Wanted<'a>,
    ) -> std::result::Result<Connection, DialError> {
        // What each address did, and whether it was only silence.
        let mut failures: Vec<(String, How)> = Vec::new();
        let mut targets: Vec<(String, SocketAddr)> = Vec::new();
        for address in addresses {
            match crate::address::resolve(address, PORT).await {
                Ok(found) => targets.extend(found.into_iter().map(|a| (address.clone(), a))),
                Err(e) => failures.push((format!("{address} ({e:#})"), How::Other)),
            }
        }
        // IPv6 first, then IPv4, each in the order given; each once.
        targets.sort_by_key(|(_, a)| a.is_ipv4());
        let mut seen = std::collections::BTreeSet::new();
        targets.retain(|(_, a)| seen.insert(*a));
        let directly = unreached::directly(&targets, !failures.is_empty());
        let direct =
            targets.into_iter().map(|(said, addr)| Box::pin(self.try_one(name, said, addr, wanted)) as Attempt<'a>);
        let unreached = match race::race(at_once, direct).await {
            Ok(conn) if conn.alpn() == Alpn::Majors => {
                return Err(majors::told(conn, name, majors_offered(wanted.alpns)).await);
            }
            Ok(conn) => return Ok(conn),
            Err(unreached) => unreached,
        };
        let wrong = unreached.wrong;
        failures.extend(unreached.failures);
        if let Some(relay) = &unreached.relay {
            failures.push((format!("the relay {} ({relay})", relay.relay), How::Other));
        }
        if !wrong.is_empty() {
            return Err(DialError::WrongKey(wrong.join("; ")));
        }
        if failures.is_empty() {
            return Err(DialError::Unreachable(format!("{name} has no address to dial")));
        }
        let hows: Vec<How> = failures.iter().map(|(_, how)| *how).collect();
        let tried = failures.into_iter().map(|(why, _)| why).collect::<Vec<_>>().join(", ");
        let why = format!("can't reach {name} at {tried}{}", unreached::hint(directly, &hows));
        Err(unreached::ended(&hows, why, unreached.relay))
    }

    async fn try_one(&self, name: &str, said: String, addr: SocketAddr, wanted: Wanted<'_>) -> Tried {
        let expect = wanted.expect;
        let shown = if said.parse::<SocketAddr>().is_ok() || said == addr.to_string() {
            said.clone()
        } else {
            format!("{said} ({addr})")
        };
        match self.connect(addr, wanted).await {
            Ok(conn) => Tried::Connected(conn),
            Err((Some(other), _))
                if matches!(expect, Expect::Key(k) if k != other)
                    || matches!(expect, Expect::Fingerprint(f) if f != other.fingerprint()) =>
            {
                Tried::Other(format!("{name} at {shown} answered with another key ({})", other.fingerprint().short()))
            }
            Err((_, why)) => Tried::Failed { how: How::of(&why), why: format!("{shown} ({why})") },
        }
    }

    /// One handshake with `addr`: the connection, or the key that answered
    /// (if one did) and why it failed.
    async fn connect(
        &self,
        addr: SocketAddr,
        wanted: Wanted<'_>,
    ) -> std::result::Result<Connection, (Option<PublicKey>, String)> {
        let expect = wanted.expect;
        let fail = |why: String| (None, why);
        let socket = (self.bind)(addr).map_err(|e| fail(format!("no socket to dial from: {e}")))?;
        // Asked for before anything is sent: the machine saying that
        // nothing listens there.
        let listening = NotListening::watch(&socket, addr);
        let runtime = quinn::default_runtime().ok_or_else(|| fail("no async runtime".into()))?;
        let endpoint = quinn::Endpoint::new(quinn::EndpointConfig::default(), None, socket, runtime)
            .map_err(|e| fail(format!("{e}")))?;
        let (tls, seen) = tls::client(&self.key, expect, wanted.alpns).map_err(|e| fail(format!("TLS: {e}")))?;
        let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).map_err(|e| fail(format!("{e}")))?;
        let mut config = quinn::ClientConfig::new(Arc::new(crypto));
        let transport = transport(self.timers, false, wanted.carries.reopens()).map_err(|e| fail(format!("{e:#}")))?;
        config.transport_config(Arc::new(self.controlled(wanted.carries.shape(transport))));
        let connecting = endpoint.connect_with(config, addr, tls::SERVER_NAME).map_err(|e| fail(format!("{e}")))?;
        let result = tokio::select! {
            result = tokio::time::timeout(self.patience, connecting) => result,
            // A fact, where patience is only a guess: given up on now.
            _ = listening.said() => return Err(fail(NOT_LISTENING.into())),
        };
        Ok(dialed_straight(answered(result, expect, &seen)?, endpoint, listening, wanted.carries))
    }
}
