//! A dialer's place at one relay: one connection to the relay, proved
//! with this home's key, shared by every machine this process dials there. A
//! relay allows a key only a few connections, and one dial to each machine on
//! each, so every connection to a machine goes on that machine's one dial.
//!
//! Its sockets ([`sockets`]) are each bound to one local address, within
//! one epoch of that address's interface: one on each preferred
//! address of a settled interface with a default route, and one on any
//! other address a flow goes out from. The connection to the relay goes
//! out of the socket for the address the system reaches the relay from,
//! and is taken over from another only when that socket closes, the route
//! to the relay leaves by another interface, or the relay stops answering
//! ([`super::follow`]): a change on one interface touches only that
//! interface's sockets. Probes go out of the socket for the address
//! the system reaches their destination from, and a connection dialed
//! straight out of the socket that proved its path ([`super::direct`]).
//! Nothing a socket sends links two networks: once its epoch ends it
//! closes, silently.
//!
//! A place lasts while anything uses it: a dial, a session (its upkeep
//! and its moves), an attempt. When its
//! connection to the relay is over (its place at the relay gone, the relay
//! restarted) the place makes a fresh one, after the backoff's waits, for as long
//! as it is used ([`keeper`]). When the last use is gone it is left: the
//! relay is told so and forgets it ([`Link::leave`]).

mod dials;
mod keeper;
pub(crate) mod places;
mod ranking;
mod reader;
mod relaying;
pub(crate) mod socket;
mod sockets;
mod sockets_here;
mod taking_over;

use super::dialed::{DialSocket, Route};
use super::direct::OwnAddresses;
use super::direct::beneath::{Beneath, RelayFlow};
use super::direct::exchange::ToldSocket;
use super::direct::landed::Landed;
use super::direct::paths::sending::Pinging;
use super::direct::paths::{Making, Paths};
use super::direct::prober::Proof;
use super::direct::send_rule::Pair;
use super::direct::system_networks::looks::Looks;
use super::direct::system_networks::snapshot::Snapshot;
use super::{ConnectFailed, DialId, Log, NotDialed, Outgoing, Over, Relay, Why, Words};
use crate::key::{DeviceKey, PublicKey};
use dials::{Dials, Open};
use places::{Leaves, Placing};
use quinn::AsyncUdpSocket;
use relaying::Relaying;
use sockets::Sockets;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

/// Makes a UDP socket of a place at a relay, bound to the local address it
/// is given on a port the system picks ([`place_sockets`]).
pub type PlaceSockets = Arc<dyn Fn(IpAddr) -> std::io::Result<Arc<dyn AsyncUdpSocket>> + Send + Sync>;

/// A session waiting for its place's connection to the relay
/// ([`Place::waiting`]), until dropped.
pub(crate) struct Waiting(Arc<tokio::sync::watch::Sender<usize>>);

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.send_modify(|waiting| *waiting -= 1);
    }
}

/// What a place is made with, besides its relay and key.
pub(crate) struct MadeWith {
    pub bind: PlaceSockets,
    pub own: OwnAddresses,
    pub placing: Placing,
}

/// The sockets of places at relays: each bound to its address on a port
/// the system picks.
pub(crate) fn place_sockets() -> PlaceSockets {
    Arc::new(|ip| {
        let socket = std::net::UdpSocket::bind(SocketAddr::new(ip, 0))?;
        let runtime = quinn::default_runtime().ok_or_else(|| std::io::Error::other("no async runtime"))?;
        runtime.wrap_udp_socket(socket)
    })
}

/// Why a dialer got no place at a relay: the relay wasn't reached, as a
/// case, or this machine had no socket to reach it from, in words.
#[derive(Debug)]
pub(crate) enum PlaceFailed {
    Unreached(ConnectFailed),
    Other(String),
}

impl PlaceFailed {
    /// The relay `host` wasn't reached, as `why` says.
    fn unreached(host: &str, why: Why) -> PlaceFailed {
        PlaceFailed::Unreached(ConnectFailed { relay: host.to_string(), why })
    }
}

impl std::fmt::Display for PlaceFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlaceFailed::Unreached(failed) => failed.fmt(f),
            PlaceFailed::Other(why) => f.write_str(why),
        }
    }
}

pub(crate) struct Place {
    /// The relay, and the key the place proves there: what a fresh
    /// connection is made with.
    relay: Arc<dyn Relay>,
    key: DeviceKey,
    /// The connection to the relay, and its state.
    relaying: tokio::sync::watch::Sender<Relaying>,
    dials: Arc<Mutex<Dials>>,
    /// Held while a dial is asked of the relay: one at a time, so two
    /// connections to one machine never ask for its dial twice.
    asking: tokio::sync::Mutex<()>,
    sockets: Mutex<Sockets>,
    paths: Arc<Paths>,
    /// The process's looks at its networks, held while the place lasts:
    /// its sockets' epochs are numbered by them.
    looks: Arc<Looks>,
    /// What binds each socket.
    bind: PlaceSockets,
    /// The relay's addresses as first found: what the system is asked the
    /// way to, when its connection doesn't say where it reached it.
    relay_addresses: Vec<SocketAddr>,
    log: Option<Log>,
    /// The place has said it has no socket, and not yet that it has one.
    said_no_socket: AtomicBool,
    /// How many sessions of the place wait for its connection to the relay
    /// (resuming, or moving back through it): while any does, the place
    /// makes a fresh connection soon ([`keeper`]).
    waiting: Arc<tokio::sync::watch::Sender<usize>>,
    /// Where the leaves of places whose last use is gone are kept, for
    /// the process to wait for as it ends.
    leaves: Leaves,
    /// What reads the connection to the relay, follows it to where the
    /// machine reaches the relay from, and makes a fresh connection when it
    /// is over ([`keeper`]); told once the place's last use is gone, when
    /// it gives the place at the relay up.
    keeping: Mutex<Option<(tokio::task::JoinHandle<()>, tokio::sync::oneshot::Sender<()>)>>,
}

impl Drop for Place {
    /// The place's last use is gone, so its place at the relay is given
    /// up ([`Link::leave`]) and the relay forgets it at once: said only
    /// while connected (a take-over under way is waited for first, by
    /// the leave itself), by its keeper, which reads the connection
    /// meanwhile and is kept among the process's leaves, so a process that
    /// ends waits for it.
    fn drop(&mut self) {
        if let Some((keeping, gone)) = self.keeping.lock().unwrap().take() {
            // Told, it leaves; already over, it hears nothing.
            let _ = gone.send(());
            self.leaves.wait_for(keeping);
        }
    }
}

impl Place {
    async fn reach(relay: Arc<dyn Relay>, key: &DeviceKey, making: MadeWith) -> Result<Arc<Place>, PlaceFailed> {
        let MadeWith { bind, own, placing } = making;
        let Placing { log, networks, leaves } = placing;
        let host = relay.host().to_string();
        let found = crate::address::resolve(&host, relay.port()).await;
        let unresolved = |e: anyhow::Error| Why::Unresolved(Words::new(format!("{e:#}")));
        let relay_addresses = found.map_err(|e| PlaceFailed::unreached(&host, unresolved(e)))?;
        let unbound = SocketAddr::new(std::net::Ipv4Addr::UNSPECIFIED.into(), 0);
        let quiet = yori_proto::timers::get().direct_quiet;
        let making = Making { own: own.clone(), quiet, local: unbound, log: log.clone(), networks };
        let paths = Arc::new(Paths::new(making));
        paths.reaches_relay(&host);
        let mut sockets = Sockets::default();
        let (looks, snapshot) = sockets_here::first_look(&paths).await.map_err(PlaceFailed::Other)?;
        let with = sockets::With { bind: &bind, paths: &paths, link: None, relay_socket: None };
        let socket = sockets_here::relays_first(&mut sockets, &with, &snapshot, &relay_addresses)
            .map_err(|e| PlaceFailed::Other(format!("no socket to reach the relay {host} from: {e}")))?;
        // Its pair evaluated before its first send, and nothing sent
        // while it fails.
        let toward: Vec<IpAddr> = relay_addresses.iter().map(SocketAddr::ip).collect();
        if !socket.udp.filter().evaluate(&toward).await {
            let why = format!("no way to the relay {host} from {} holds the send rule", socket.local.ip());
            return Err(PlaceFailed::Other(why));
        }
        let from = Outgoing::filtered(&socket.endpoint, socket.udp.filter());
        let reached = relay.connect(&from, key, &paths.networks()).await.map_err(PlaceFailed::Unreached)?;
        let relay_socket = socket.id;
        let place = Arc::new(Place {
            relay,
            key: key.clone(),
            relaying: tokio::sync::watch::channel(Relaying::Connected { link: reached.link.clone(), relay_socket }).0,
            dials: Arc::default(),
            asking: tokio::sync::Mutex::new(()),
            sockets: Mutex::new(sockets),
            paths,
            looks,
            bind,
            relay_addresses,
            log,
            said_no_socket: AtomicBool::new(false),
            waiting: Arc::new(tokio::sync::watch::channel(0).0),
            leaves,
            keeping: Mutex::new(None),
        });
        let (gone, told_gone) = tokio::sync::oneshot::channel();
        let keeping = keeper::keep(Arc::downgrade(&place), reached, relay_socket, told_gone);
        *place.keeping.lock().unwrap() = Some((tokio::spawn(keeping), gone));
        Ok(place)
    }

    /// A session of the place waits for its connection to the relay, for
    /// as long as what this returns is kept.
    pub(crate) fn waiting(&self) -> Waiting {
        self.waiting.send_modify(|waiting| *waiting += 1);
        Waiting(self.waiting.clone())
    }

    /// A socket on the dial to the machine with the key `to`: the dial
    /// already open to it, or one asked of the relay now.
    /// While the place makes a fresh connection to the relay, the dial
    /// waits for it.
    pub(crate) async fn dial(self: &Arc<Self>, to: PublicKey) -> Result<DialSocket, NotDialed> {
        let _asking = self.asking.lock().await;
        let route = Arc::new(Route::default());
        let joined = self.dials.lock().unwrap().join(to, &route);
        let (dial, stable) = match joined {
            Some(joined) => joined,
            None => self.ask(to, &route).await?,
        };
        Ok(DialSocket::new(self.clone(), dial, stable, route))
    }

    /// Ask the relay for a dial to `to`, with `route` the first
    /// connection on it: the dial, and the address quinn knows its
    /// machine by.
    async fn ask(&self, to: PublicKey, route: &Arc<Route>) -> Result<(DialId, SocketAddr), NotDialed> {
        let link = self.connected().await?;
        self.dials.lock().unwrap().ended_unopened = Some(Vec::new());
        let dialed = link.dial(to).await;
        let mut dials = self.dials.lock().unwrap();
        let ended = dials.ended_unopened.take().unwrap_or_default();
        let dial = dialed?;
        if ended.contains(&dial) {
            return Err(NotDialed::NotThere("the machine with that key hung up at once".into()));
        }
        let stable = dials.stables.next();
        dials.open.insert(dial, Open { to, stable, routes: vec![route.clone()] });
        Ok((dial, stable))
    }

    /// Where the socket the connection to the relay was last proved on is
    /// bound: where a direct path would go out from.
    pub(super) fn local(&self) -> SocketAddr {
        let relay_socket = self.relaying.borrow().relay_socket();
        let socket = relay_socket.and_then(|id| self.sockets.lock().unwrap().get(id));
        socket.map_or_else(|| SocketAddr::new(std::net::Ipv4Addr::UNSPECIFIED.into(), 0), |socket| socket.local)
    }

    /// Send `packet` on `dial`; dropped if it can't go.
    pub(super) fn send(&self, dial: DialId, packet: &[u8]) {
        if let Some(link) = self.link() {
            link.send(dial, packet);
        }
    }

    /// The connection with `route` on `dial` is done: the dial is hung
    /// up once no connection is on it.
    pub(super) fn leave(&self, dial: DialId, route: &Arc<Route>) {
        let mut dials = self.dials.lock().unwrap();
        let Some(open) = dials.open.get_mut(&dial) else { return };
        open.routes.retain(|other| !Arc::ptr_eq(other, route));
        if open.routes.is_empty() {
            dials.open.remove(&dial);
            if let Some(link) = self.link() {
                link.hang_up(dial);
            }
        }
    }
}

impl Beneath for Place {
    fn paths(&self) -> &Arc<Paths> {
        &self.paths
    }

    fn pinging_toward(&self, to: SocketAddr) -> Option<Pinging> {
        let socket = self.socket_toward(to)?;
        socket.used();
        Some(Pinging { udp: socket.udp.clone(), local: socket.local, socket: socket.id, source: None })
    }

    /// Each socket is bound to one address, which its number says.
    fn pinging_from(&self, landed: Landed) -> Option<Pinging> {
        let socket = self.sockets.lock().unwrap().get(landed.socket)?;
        socket.used();
        Some(Pinging { udp: socket.udp.clone(), local: socket.local, socket: socket.id, source: None })
    }

    /// Told only while the connection to the relay is proved on an open
    /// socket of the place's, over UDP: the address its relay sees for that
    /// socket, never one a take-over has yet to replace.
    fn public(&self) -> Option<SocketAddr> {
        let Relaying::Connected { link, relay_socket } = self.relaying.borrow().clone() else { return None };
        let open = self.sockets.lock().unwrap().get(relay_socket).is_some();
        (open && link.over() == Over::Udp).then(|| link.public_address()).flatten()
    }

    fn relay_at(&self) -> Option<SocketAddr> {
        self.link().and_then(|link| link.relay_address())
    }

    /// The connection to the relay, from the socket it was proved on.
    fn relay_flow(&self) -> Option<RelayFlow> {
        let (socket, link) = (self.relay_socket_open()?, self.link()?);
        let pair = Pair::new(socket.local.ip(), link.relay_address()?.ip());
        let cut = RelayFlow::cut_over_tcp(&link, socket.local);
        Some(RelayFlow { pair, filter: socket.udp.filter().clone(), cut })
    }

    /// Close the sockets the look found gone and bind those missing: whether
    /// the socket the connection to the relay was proved on closed, which takes
    /// it over from elsewhere.
    fn looked(&self, snapshot: &Snapshot) -> bool {
        let link = self.link();
        let relay_socket = self.relaying.borrow().relay_socket();
        let with = sockets::With { bind: &self.bind, paths: &self.paths, link: link.as_ref(), relay_socket };
        let idle = yori_proto::timers::get().relay_stable;
        let looked = self.sockets.lock().unwrap().look(snapshot, &with, idle);
        if looked.full {
            self.say(format!("yori: the place at the relay {} has as many sockets as it keeps", self.relay.host()));
        }
        looked.relay_closed
    }

    fn told(&self, snapshot: &Snapshot) -> Vec<ToldSocket> {
        let (relay_socket, public) = (self.relaying.borrow().relay_socket(), self.public());
        self.sockets.lock().unwrap().told(snapshot, &self.paths.own(), relay_socket, public)
    }

    /// Each from the socket for where the system reaches it from, bound
    /// on demand.
    fn queue_pings(&self, tos: &[SocketAddr]) {
        for to in tos {
            if let Some(socket) = self.socket_toward(*to) {
                socket.udp.filter().queue_toward(&[to.ip()]);
            }
        }
    }

    /// The path's socket closed, or the send rule failed for its pair.
    fn path_dead(&self, proof: &Proof) -> bool {
        let Some(socket) = self.sockets.lock().unwrap().get(proof.landed.socket) else { return true };
        socket.udp.filter().fails(Pair::new(socket.local.ip(), proof.from.ip()))
    }
}

impl Place {
    /// The open socket the connection to the relay was last proved on.
    fn relay_socket_open(&self) -> Option<Arc<socket::Socket>> {
        let relay_socket = self.relaying.borrow().relay_socket()?;
        self.sockets.lock().unwrap().get(relay_socket)
    }
}

#[cfg(test)]
mod tests;
