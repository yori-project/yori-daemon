//! A dialer's place's sockets: one for each local address in each epoch
//! of its interface, bound eagerly on the preferred addresses of settled
//! interfaces with a default route and on demand elsewhere, at most
//! [`super::ranking::MOST`] open; the current socket for each address, and
//! older ones while they are used. A socket whose epoch ends, whose interface
//! goes or whose address leaves closes silently at the look that sees it; one
//! bound on demand closes `relay_stable` after its last flow. What the place
//! tells the other ends of its sessions is read from them ([`Sockets::told`]).

use super::PlaceSockets;
use super::ranking::{Kind, Rank, Ranked, Room, room_for};
use super::socket::{Binding, On, Socket};
use crate::relay::Link;
use crate::relay::direct::exchange::ToldSocket;
use crate::relay::direct::landed::SocketId;
use crate::relay::direct::own::{OwnAddresses, reachable};
use crate::relay::direct::paths::Paths;
use crate::relay::direct::system_networks::reading::AddressState;
use crate::relay::direct::system_networks::snapshot::{Holding, Snapshot, Tracked};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Weak};
use tokio::time::Instant;

#[derive(Default)]
pub(crate) struct Sockets {
    open: Vec<Entry>,
    /// It said it has as many sockets as it keeps, and hasn't bound one
    /// since.
    said_full: bool,
    /// Addresses a flow wanted a socket at on demand before their
    /// interface settled, or before they were preferred: each bound at the
    /// look that finds it so, forgotten once its interface no longer
    /// holds it; at most [`super::ranking::MOST`].
    waiting: Vec<IpAddr>,
}

/// One open socket.
struct Entry {
    socket: Weak<Socket>,
    /// The place's own hold, while it is the current socket for its
    /// address.
    held: Option<Arc<Socket>>,
}

/// What binding and closing sockets work with.
pub(crate) struct With<'a> {
    pub bind: &'a PlaceSockets,
    pub paths: &'a Arc<Paths>,
    /// The place's connection to the relay, cut where it goes out of a
    /// socket that closes.
    pub link: Option<&'a Arc<dyn Link>>,
    /// The socket that connection was last proved on.
    pub relay_socket: Option<SocketId>,
}

/// A socket wanted: on which address, where, why, and whether for the
/// relay.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Wanted {
    pub ip: IpAddr,
    pub on: On,
    pub kind: Kind,
    pub relay: bool,
}

/// What a look did to the sockets.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Looked {
    /// The socket the relay connection was proved on closed.
    pub relay_closed: bool,
    /// It said it has as many sockets as it keeps.
    pub full: bool,
}

impl Sockets {
    /// The current socket for `ip`.
    pub(crate) fn current(&self, ip: IpAddr) -> Option<Arc<Socket>> {
        let ip = ip.to_canonical();
        self.open.iter().filter_map(|entry| entry.held.clone()).find(|socket| socket.local.ip() == ip)
    }

    /// The open socket numbered `id`, current or older.
    pub(crate) fn get(&self, id: SocketId) -> Option<Arc<Socket>> {
        self.alive().find(|socket| socket.id == id)
    }

    fn alive(&self) -> impl Iterator<Item = Arc<Socket>> + '_ {
        self.open.iter().filter_map(|entry| entry.socket.upgrade()).filter(|socket| !socket.is_closed())
    }

    /// Bind a socket as `wanted` says, in place of the current socket for
    /// its address if there is one, within the cap ([`room_for`]). `None`:
    /// none could be (no room, or the bind failed, which the next look
    /// tries again).
    pub(crate) fn bind(&mut self, wanted: Wanted, with: &With<'_>) -> Option<Arc<Socket>> {
        let id = self.number();
        let rank = Rank {
            relay: wanted.relay,
            kind: wanted.kind,
            index: wanted.on.index,
            address: wanted.ip,
            current: true,
            number: id,
        };
        match room_for(&self.ranked(with.relay_socket), &rank) {
            Room::Free => {}
            Room::Displacing(lowest) => self.close(lowest, with),
            Room::Full => return None,
        }
        let binding = Binding { ip: wanted.ip, on: wanted.on, kind: wanted.kind, id };
        let socket = Socket::bind(with.bind, binding, with.paths).ok()?;
        for entry in &mut self.open {
            if entry.held.as_ref().is_some_and(|held| held.local.ip() == wanted.ip.to_canonical()) {
                entry.held = None;
            }
        }
        self.open.push(Entry { socket: Arc::downgrade(&socket), held: Some(socket.clone()) });
        self.said_full = false;
        Some(socket)
    }

    /// A flow wants a socket at `ip`, which no settled interface holds
    /// preferred yet: one is bound there at the look that finds one does.
    pub(crate) fn bind_once_settled(&mut self, ip: IpAddr) {
        let ip = ip.to_canonical();
        if !self.waiting.contains(&ip) && self.waiting.len() < super::ranking::MOST {
            self.waiting.push(ip);
        }
    }

    /// Whether binding `wanted` now finds no room: said once until a
    /// socket is bound.
    pub(crate) fn full_for(&mut self, wanted: &Wanted, relay_socket: Option<SocketId>) -> bool {
        let rank = Rank {
            relay: wanted.relay,
            kind: wanted.kind,
            index: wanted.on.index,
            address: wanted.ip,
            current: true,
            number: SocketId(u32::MAX),
        };
        let full = room_for(&self.ranked(relay_socket), &rank) == Room::Full;
        full && !std::mem::replace(&mut self.said_full, true)
    }

    /// A random number no open socket has.
    fn number(&self) -> SocketId {
        loop {
            let mut bytes = [0u8; 4];
            getrandom::fill(&mut bytes).expect("the system's random numbers");
            let id = SocketId(u32::from_ne_bytes(bytes));
            if self.alive().all(|socket| socket.id != id) {
                return id;
            }
        }
    }

    /// Every open socket, as the cap weighs it.
    fn ranked(&self, relay_socket: Option<SocketId>) -> Vec<Ranked> {
        let ranked = self.open.iter().filter_map(|entry| {
            let socket = entry.socket.upgrade().filter(|socket| !socket.is_closed())?;
            let relay = Some(socket.id) == relay_socket;
            let current = entry.held.is_some();
            // Held here, by `entry.held` and `socket`: any more is a flow.
            let carries = relay || Arc::strong_count(&socket) > 1 + usize::from(current);
            let (index, address, number, kind) = (socket.on.index, socket.local.ip(), socket.id, socket.kind);
            Some(Ranked { rank: Rank { relay, kind, index, address, current, number }, carries })
        });
        ranked.collect()
    }

    /// Close the socket numbered `id` silently, and forget it.
    fn close(&mut self, id: SocketId, with: &With<'_>) {
        if let Some(socket) = self.get(id) {
            socket.close(with.link);
        }
        self.open.retain(|entry| entry.socket.upgrade().is_some_and(|socket| socket.id != id && !socket.is_closed()));
    }

    /// The socket `old`, current for its address, gives way to a fresh one
    /// there for the relay, and gives the relay up: it lives on only
    /// while what was made on it uses it.
    pub(crate) fn replace(&mut self, old: &Arc<Socket>, with: &With<'_>) -> Option<Arc<Socket>> {
        let wanted = Wanted { ip: old.local.ip(), on: old.on, kind: old.kind, relay: true };
        let fresh = self.bind(wanted, with)?;
        old.carrier.gives_up_the_relay();
        Some(fresh)
    }

    /// Act on a look that published `snapshot`, at `now`: close each
    /// socket whose epoch ended, whose interface went or whose address
    /// left, and each bound on demand that nothing has used for
    /// `idle`; then bind the sockets missing on settled interfaces
    /// with a default route, on the addresses a place tells.
    pub(crate) fn look(&mut self, snapshot: &Snapshot, with: &With<'_>, idle: std::time::Duration) -> Looked {
        let now = Instant::now();
        let mut looked = Looked::default();
        for socket in self.alive().collect::<Vec<_>>() {
            let relay = Some(socket.id) == with.relay_socket;
            let gone = !still_there(&socket, snapshot);
            let unused = socket.kind == Kind::OnDemand
                && !relay
                && Arc::strong_count(&socket) <= 2
                && now.saturating_duration_since(socket.last_used()) >= idle;
            if gone || unused {
                looked.relay_closed |= relay;
                self.close(socket.id, with);
            }
        }
        self.open.retain(|entry| entry.socket.strong_count() > 0);
        for wanted in eager(snapshot) {
            if self.current(wanted.ip).is_some() {
                continue;
            }
            if self.full_for(&wanted, with.relay_socket) {
                looked.full = true;
            }
            self.bind(wanted, with);
        }
        for ip in std::mem::take(&mut self.waiting) {
            self.bind_if_settled(ip, snapshot, with);
        }
        looked
    }

    /// The socket a flow wanted at `ip` before `snapshot`: bound once a
    /// settled interface holds it preferred, waited for while an interface
    /// holds it otherwise, forgotten once none does.
    fn bind_if_settled(&mut self, ip: IpAddr, snapshot: &Snapshot, with: &With<'_>) {
        if self.current(ip).is_some() {
            return;
        }
        match wanted_at(snapshot, ip, false) {
            Some(wanted) => drop(self.bind(wanted, with)),
            None if snapshot.holding(ip).is_some() => self.waiting.push(ip),
            None => {}
        }
    }

    /// What the place tells: the socket
    /// its connection to the relay was proved on first, with `public`,
    /// where the relay sees it, before its own address; then the sockets
    /// bound on demand for a flow; then the current socket of each address
    /// bound eagerly, in the binding order; each by its number, which the
    /// probe ids of that socket go by, with none where it has no
    /// address another machine could reach, since its pings go by its
    /// number all the same. Only preferred addresses another machine could
    /// reach (all of a test's, as listed); what is told is bounded as it is
    /// told ([`ToldSocket`]).
    pub(crate) fn told(
        &self,
        snapshot: &Snapshot,
        own: &OwnAddresses,
        relay_socket: Option<SocketId>,
        public: Option<SocketAddr>,
    ) -> Vec<ToldSocket> {
        let mut ranked = self.ranked(relay_socket);
        ranked.retain(|ranked| ranked.rank.current || ranked.rank.relay);
        ranked.sort_by_key(|ranked| told_first(&ranked.rank));
        let public = public.filter(|public| matches!(own, OwnAddresses::Found) && reachable(public.ip()));
        let at = |ranked: &Ranked| {
            let socket = self.get(ranked.rank.number)?;
            let public = public.filter(|_| Some(socket.id) == relay_socket);
            let addresses: Vec<SocketAddr> = public.into_iter().chain(told_at(&socket, snapshot)).collect();
            Some(ToldSocket { socket: socket.id.0, addresses })
        };
        ranked.iter().filter_map(at).collect()
    }
}

/// The order a place tells its sockets in: the relay's, then those bound
/// on demand, then the eager ones in the binding order.
fn told_first(rank: &Rank) -> (bool, bool, u32, u32, IpAddr) {
    let (eager, metric) = match rank.kind {
        Kind::Eager { metric } => (true, metric),
        Kind::OnDemand => (false, 0),
    };
    (!rank.relay, eager, metric, rank.index, rank.address)
}

/// Whether `socket`'s interface is still in the epoch it was bound in, and
/// still holds its address; or, for one bound to no address, whether the
/// networks still can't be read.
fn still_there(socket: &Socket, snapshot: &Snapshot) -> bool {
    if socket.on == On::UNBOUND {
        return snapshot.unreadable;
    }
    let tracked = snapshot.interfaces.iter().find(|tracked| tracked.index == socket.on.index);
    tracked.is_some_and(|tracked| tracked.epoch == socket.on.epoch && holds(tracked, socket.local.ip()))
}

fn holds(tracked: &Tracked, ip: IpAddr) -> bool {
    tracked.addresses.iter().any(|held| held.ip == ip.to_canonical())
}

/// A socket wanted at `ip`, as `snapshot` has it: in its interface's
/// epoch, eager where that has a default route and on demand where not,
/// for the relay or not. `None`: no settled interface holds it preferred.
pub(crate) fn wanted_at(snapshot: &Snapshot, ip: IpAddr, relay: bool) -> Option<Wanted> {
    let tracked = snapshot.holding(ip).filter(|tracked| tracked.settled)?;
    let held = tracked.addresses.iter().find(|held| held.ip == ip.to_canonical())?;
    if held.state != AddressState::Preferred {
        return None;
    }
    let kind = tracked.default_route.map_or(Kind::OnDemand, |metric| Kind::Eager { metric });
    Some(Wanted { ip: ip.to_canonical(), on: On { index: tracked.index, epoch: tracked.epoch }, kind, relay })
}

/// The sockets a place binds eagerly, in the binding order: on each
/// preferred address a place tells of each settled interface with a default
/// route, by the route's metric, then interface index, then address.
fn eager(snapshot: &Snapshot) -> Vec<Wanted> {
    let mut wanted: Vec<Wanted> = Vec::new();
    for tracked in snapshot.interfaces.iter().filter(|tracked| tracked.settled) {
        let Some(metric) = tracked.default_route else { continue };
        let on = On { index: tracked.index, epoch: tracked.epoch };
        let tellable = tracked.addresses.iter().filter(|held| held.state == AddressState::Preferred);
        let tellable = tellable.filter(|held| tells(held));
        wanted.extend(tellable.map(|held| Wanted { ip: held.ip, on, kind: Kind::Eager { metric }, relay: false }));
    }
    wanted.sort_by_key(|wanted| (wanted.kind_metric(), wanted.on.index, wanted.ip));
    wanted
}

impl Wanted {
    fn kind_metric(&self) -> u32 {
        match self.kind {
            Kind::Eager { metric } => metric,
            Kind::OnDemand => u32::MAX,
        }
    }
}

/// Whether a place tells `held` when it has a socket there: an address
/// another machine could reach, or any a test listed, as it listed it.
fn tells(held: &Holding) -> bool {
    held.port.is_some() || reachable(held.ip)
}

/// Where `socket` is told at, if it is: its preferred address, at its
/// port (a test's at the port listed).
fn told_at(socket: &Socket, snapshot: &Snapshot) -> Option<SocketAddr> {
    let ip = socket.local.ip();
    let tracked = snapshot.interfaces.iter().find(|tracked| tracked.index == socket.on.index)?;
    let held = tracked.addresses.iter().find(|held| held.ip == ip.to_canonical())?;
    let preferred = held.state == AddressState::Preferred && tells(held);
    preferred.then(|| SocketAddr::new(ip, held.port.unwrap_or(socket.local.port())))
}

#[cfg(test)]
mod tests;
