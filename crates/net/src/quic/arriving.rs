//! What arrives at a listener: its
//! endpoint on the socket that hears direct addresses and the relay
//! alike, where each connection attempt came from as the limits count
//! it, and the configuration each is taken with.

use super::moving::handover::token_of;
use super::moving::session::{Held, Session, Underlying};
use super::moving::sessions::Sessions;
use super::reopening::Inner;
use super::slot::Slot;
use super::through::{relayed_transport, with_datagrams};
use super::via::Relayed;
use super::{
    ACCEPTED_WINDOW, Alpn, Asks, Connection, Counts, Listener, Remote, Reopens, Said, Timers, Told, Via,
    agreed_to_move, canonical, handshake_time, probes_when_asked, transport,
};
use crate::key::{DeviceKey, PublicKey};
use crate::relay::AtRelay;
use crate::relay::arrivals::Quiet;
use crate::relay::direct::OwnAddresses;
use crate::relay::direct::beneath::Beneath as _;
use crate::relay::direct::paths::{Making, Paths};
use crate::relay::direct::probe::End;
use crate::relay::direct::upkeep::{self, Placed};
use crate::relay::listening::ListenSocket;
use crate::relay::stable::is_stable;
use anyhow::{Context as _, Result};
use std::sync::{Arc, Mutex};

/// A listener's endpoint, and what is known of where things come from.
pub(super) struct Arriving {
    pub endpoint: quinn::Endpoint,
    socket: Arc<ListenSocket>,
    server: quinn::ServerConfig,
    timers: Timers,
    /// The connections that can move here, for the moves that come.
    sessions: Arc<Sessions>,
}

/// Where a connection attempt came from.
#[derive(Clone, Copy, Debug)]
pub(super) enum Came {
    /// Straight from its address; `from_a_path` when a ping of a
    /// connection here came from there lately: the other end of one moving
    /// here.
    Straight { at: std::net::SocketAddr, from_a_path: bool },
    /// Through the relay, from where the relay said its dialer is,
    /// which is counted apart from every real address.
    Relayed { reported: Option<std::net::SocketAddr> },
}

impl Came {
    /// What it is counted and spoken of by.
    pub(super) fn remote(&self) -> Remote {
        match *self {
            Came::Straight { at, .. } => Remote::Direct(at),
            Came::Relayed { reported } => Remote::Relayed { reported },
        }
    }

    /// What a connection made of it keeps as where its other end is,
    /// when it came through the relay.
    pub(super) fn relayed(&self) -> Option<Remote> {
        matches!(self, Came::Relayed { .. }).then(|| self.remote())
    }

    /// Whether a connection made of it is one that may move: through the
    /// relay, or straight from where its pings came.
    fn moves(&self) -> bool {
        matches!(self, Came::Relayed { .. } | Came::Straight { from_a_path: true, .. })
    }
}

/// What a listener's endpoint serves with: its server's settings, its
/// timers, and what the system says of its networks, where the process
/// gives it.
pub(super) struct Serving {
    pub server: quinn::ServerConfig,
    pub timers: Timers,
    pub networks: Option<crate::relay::SystemNetworks>,
}

impl Arriving {
    /// The endpoint that takes `serving`'s connections on `udp`, felt at
    /// once by those it had when it starts again with `key`
    /// ([`super::restarted`]), and the endpoint that reaches a relay from
    /// that same socket.
    pub(super) fn on(
        udp: Arc<dyn quinn::AsyncUdpSocket>,
        key: &DeviceKey,
        serving: Serving,
        said: Arc<Said>,
    ) -> Result<(Arriving, quinn::Endpoint)> {
        let Serving { server, timers, networks } = serving;
        let runtime = quinn::default_runtime().context("no async runtime")?;
        let local = udp.local_addr().context("starting the QUIC endpoint")?;
        let quiet = Quiet { unheard: handshake_time(), heard: timers.idle_timeout };
        let own = OwnAddresses::of_this_process();
        if let Some(note) = own.note() {
            said.note("test-addresses", || note);
        }
        let quiet_after = yori_proto::timers::get().direct_quiet;
        let paths = Paths::new(Making { own, quiet: quiet_after, local, log: Some(said.log.clone()), networks });
        let (socket, beside) = ListenSocket::new(udp, said, quiet, Arc::new(paths));
        let config = super::restarted::listener_endpoint_config(key);
        let endpoint =
            quinn::Endpoint::new_with_abstract_socket(config, Some(server.clone()), socket.clone(), runtime.clone())
                .context("starting the QUIC endpoint")?;
        let beside_config = crate::relay::connection_ids::endpoint_config();
        let beside = quinn::Endpoint::new_with_abstract_socket(beside_config, None, beside, runtime)
            .context("starting the endpoint that reaches a relay")?;
        let sessions = Arc::default();
        Ok((Arriving { endpoint, socket, server, timers, sessions }, beside))
    }

    /// The listener's place at a relay, which `beside` reaches.
    pub(super) fn at_relay(&self, beside: quinn::Endpoint, key: &DeviceKey, said: &Said) -> AtRelay {
        AtRelay::new(self.socket.clone(), beside, key.clone(), said.log.clone(), self.sessions.clone())
    }

    /// Where `incoming` came from.
    pub(super) fn came(&self, incoming: &quinn::Incoming) -> Came {
        let address = canonical(incoming.remote_address());
        if !is_stable(address) {
            let from_a_path = self.socket.paths().pinged_from(address);
            return Came::Straight { at: address, from_a_path };
        }
        // A dial that ended since came from nowhere that is known.
        let reported = self.socket.arrival(address).map(|arrival| arrival.reported);
        Came::Relayed { reported }
    }

    /// What a connection that arrives as `came` is made with, once its
    /// handshake is done: one through the relay on the client protocol
    /// can move from path to path ([`super::moving`]), and one that moves
    /// takes another's place here.
    pub(super) fn accepting(&self, came: Came, controllers: Controllers) -> Accepting {
        Accepting { controllers, came, socket: self.socket.clone(), sessions: self.sessions.clone() }
    }

    /// The listener's configuration with a transport of this connection's
    /// own: every controller quinn builds for it asks for a probe
    /// through `controllers` ([`super::Reopens`]), and follows the
    /// controller chosen there once the handshake names the protocol. One that came through the
    /// relay keeps to what a relay carries; it, and one straight from
    /// where its pings came, which is one moving here, take the datagrams
    /// that tell addresses and keep to their path for life: a move is a
    /// new connection, never quinn's migration, so nothing carries a
    /// connection from one network to another as itself. Any other is a
    /// direct dial, as before, even one that turns out to be the first
    /// connection of one that can move ([`super::ALPN_MOVABLE`]), which isn't
    /// known until its handshake is done: it tells no address until another
    /// connection carries it.
    pub(super) fn config_for(&self, came: Came, controllers: &Controllers) -> Option<Arc<quinn::ServerConfig>> {
        let moving = came.moves();
        let reopens = Reopens { asks: Some(controllers.asks.clone()), inner: controllers.inner.clone() };
        let transport = match came {
            Came::Relayed { .. } => relayed_transport(self.timers, true, reopens),
            Came::Straight { from_a_path: true, .. } => transport(self.timers, true, reopens).map(with_datagrams),
            Came::Straight { from_a_path: false, .. } => transport(self.timers, true, reopens),
        };
        let mut config = self.server.clone();
        config.transport_config(Arc::new(transport.ok()?));
        config.migration(!moving);
        Some(Arc::new(config))
    }
}

/// What one arriving connection's controllers share with it: what they
/// ask for a probe through, and which controller they wrap.
#[derive(Default)]
pub(super) struct Controllers {
    pub(super) asks: Asks,
    pub(super) inner: Arc<Inner>,
}

/// What an arriving connection is made with besides its handshake.
pub(super) struct Accepting {
    controllers: Controllers,
    came: Came,
    /// The listener's socket.
    socket: Arc<ListenSocket>,
    sessions: Arc<Sessions>,
}

/// Why an arriving connection gets no place among the listener's.
pub(super) enum Turned {
    /// None is free now: turned away, to try again later.
    Busy(String),
    /// A move that carries on no session here.
    NoSuchSession(String),
}

impl Turned {
    pub(super) fn why(&self) -> &str {
        match self {
            Turned::Busy(why) | Turned::NoSuchSession(why) => why,
        }
    }

    /// Close `conn`, saying so.
    pub(super) fn close(&self, conn: &Connection) {
        match self {
            Turned::Busy(why) => conn.turn_away(why),
            Turned::NoSuchSession(why) => conn.close_with(super::ended::NO_SUCH_SESSION, why),
        }
    }
}

impl Accepting {
    /// A place among `counts` for a connection of `peer` on `alpn`. A
    /// connection on `yori-move` gets one only if its key has a connection
    /// here that its daemon let go direct, which it may take the place of:
    /// strangers with keys of their own never take the places of moves.
    /// One that has none is answered "no such session" whatever its key:
    /// nothing here needs trust, and it tells a stranger no more than a refusal
    /// would.
    pub(super) fn place(&self, counts: &Arc<Mutex<Counts>>, peer: PublicKey, alpn: Alpn) -> Result<Slot, Turned> {
        if matches!(alpn, Alpn::Move(_)) && !self.sessions.may_move(&peer) {
            return Err(Turned::NoSuchSession("it carries on no connection of this key's".into()));
        }
        Slot::take(counts, peer, self.came.remote().source(), alpn).map_err(Turned::Busy)
    }

    /// The connection `conn` from the key `peer`, for `alpn`, uncounted.
    pub(super) fn connection(self, conn: quinn::Connection, peer: PublicKey, alpn: Alpn) -> Connection {
        let session = self.session(&conn, peer, alpn);
        let closing = self.came.relayed().map(|_| self.socket.arrived_through_the_relay(&conn));
        let upkeep =
            session.as_ref().and_then(|session| upkeep::keep(session.clone(), self.socket, End::Listener, None));
        // A move straight here comes from where its connection's pings came,
        // or it moves nothing.
        let moves_here = self.came.moves();
        let placed = match alpn {
            Alpn::Move(_) => moves_here.then_some(Placed::Move(self.sessions)),
            Alpn::Yori(_) | Alpn::Pair(_) => upkeep.map(|upkeep| Placed::Kept { _upkeep: upkeep }),
            Alpn::Forward(_) | Alpn::Mic(_) | Alpn::Majors => None,
        };
        if let Alpn::Forward(_) = alpn {
            self.controllers.inner.choose(super::forward::congestion());
        }
        let relayed = self.came.relayed().map(|remote| Relayed { remote, _closing: closing });
        let told = Arc::new(Told { relayed, session, ..Told::new(ACCEPTED_WINDOW) });
        let probing = probes_when_asked(&conn, &told, self.controllers.asks);
        Connection {
            inner: conn,
            peer,
            alpn,
            _slot: None,
            _endpoint: None,
            told,
            _listening: None,
            _probing: Some(probing),
            placed: placed.map(Box::new),
        }
    }

    /// For one on the client protocol that can move, through the relay or
    /// dialed straight as one that can ([`super::ALPN_MOVABLE`]): the session
    /// it starts, which a move may carry on.
    fn session(&self, conn: &quinn::Connection, peer: PublicKey, alpn: Alpn) -> Option<Arc<Session>> {
        let via = match self.came {
            Came::Relayed { .. } => Via::Relayed,
            Came::Straight { .. } if agreed_to_move(conn) => Via::Direct,
            Came::Straight { .. } => return None,
        };
        let Alpn::Yori(major) = alpn else { return None };
        let first = Underlying { conn: conn.clone(), via, held: Held::accepted(None, None) };
        let session = Session::new(token_of(conn)?, peer, major, first);
        self.sessions.keep(&session);
        Some(session)
    }
}

impl Listener {
    /// Its place at a relay: where its daemon says which relay it is to
    /// be reached through as well as directly, and sees whether it is. A
    /// listener is at no relay until told.
    pub fn relay(&self) -> AtRelay {
        self.relay.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::super::accepting::Arrival;
    use super::super::{Counts, HANDSHAKES_PER_ADDRESS, Source};

    #[test]
    fn what_a_relay_says_of_an_address_never_takes_that_addresss_own_places() {
        let mut counts = Counts::default();
        let ip = "192.0.2.7".parse().unwrap();
        for _ in 0..HANDSHAKES_PER_ADDRESS {
            assert_eq!(counts.arrive(Source::Relayed(Some(ip)), true), Arrival::Take);
        }
        assert_eq!(counts.arrive(Source::Relayed(Some(ip)), true), Arrival::FromThere);
        // The machine that is at that address still gets in.
        assert_eq!(counts.arrive(Source::Direct(ip), true), Arrival::Take);
    }

    #[test]
    fn dialers_through_one_relay_are_counted_each_at_the_address_it_says() {
        let mut counts = Counts::default();
        let (eve, oscar) = ("192.0.2.7".parse().unwrap(), "192.0.2.8".parse().unwrap());
        for _ in 0..HANDSHAKES_PER_ADDRESS {
            assert_eq!(counts.arrive(Source::Relayed(Some(eve)), true), Arrival::Take);
        }
        assert_eq!(counts.arrive(Source::Relayed(Some(eve)), true), Arrival::FromThere);
        // Another dialer the same relay passes on, at another address,
        // still gets in: the places are the address's, not the relay's.
        assert_eq!(counts.arrive(Source::Relayed(Some(oscar)), true), Arrival::Take);
    }
}
