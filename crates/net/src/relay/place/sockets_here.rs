//! Which of a dialer's place's sockets what it sends goes out of: the
//! connection to
//! the relay out of the socket for the address the system reaches the
//! relay from, once that address's interface is settled; a probe out of
//! the socket for the address the system reaches its destination from,
//! bound on demand there if the place has none; and a connection dialed
//! straight out of the socket that proved its path, while it is open.
//! While the networks can't be read, the connection to the relay goes out
//! of a socket bound to no address, from the source the system chooses,
//! and nothing else goes.

use super::Place;
use super::ranking::Kind;
use super::socket::{On, Socket};
use super::sockets::{Sockets, Wanted, With, wanted_at};
use crate::key::PublicKey;
use crate::relay::direct::paths::Paths;
use crate::relay::direct::prober::Proof;
use crate::relay::direct::send_rule::Pair;
use crate::relay::direct::straight::StraightSocket;
use crate::relay::direct::system_networks::looks::Looks;
use crate::relay::direct::system_networks::snapshot::Snapshot;
use crate::relay::{Outgoing, TakeOver};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// The process's first look at its networks, which the place's first
/// socket is bound by, and the looks, which the place holds while it
/// lasts so its sockets' epochs keep their numbers. Waited for as long as
/// a handshake may take.
pub(super) async fn first_look(paths: &Paths) -> Result<(Arc<Looks>, Arc<Snapshot>), String> {
    const UNREAD: &str = "this machine's networks can't be looked at";
    let looks = paths.networks().looks();
    let mut snapshots = looks.snapshot();
    let looked = tokio::time::timeout(crate::quic::handshake_time(), snapshots.wait_for(Option::is_some));
    let snapshot = looked.await.map_err(|_| UNREAD)?.map_err(|_| UNREAD)?.clone().ok_or(UNREAD)?;
    Ok((looks, snapshot))
}

/// The socket the place's connection to the relay first goes out of:
/// bound on the address the system reaches one of `relay`'s
/// addresses from, as `snapshot` has it; or, while the networks can't be
/// read, to no address.
pub(super) fn relays_first(
    sockets: &mut Sockets,
    with: &With<'_>,
    snapshot: &Snapshot,
    relay: &[SocketAddr],
) -> Result<Arc<Socket>, String> {
    if snapshot.unreadable {
        return unbound_for(sockets, with, relay);
    }
    let own = with.paths.own();
    let source = relay.iter().find_map(|to| own.source_toward(*to)).ok_or("no route to reach the relay by")?;
    let wanted =
        wanted_at(snapshot, source, true).ok_or_else(|| format!("{source} isn't an address of this machine's"))?;
    sockets.bind(wanted, with).ok_or_else(|| format!("no socket could be bound at {source}"))
}

/// The current socket bound to no address, of the family of the first of
/// `relay`'s addresses, or one bound now: the relay's while the networks
/// can't be read.
fn unbound_for(sockets: &mut Sockets, with: &With<'_>, relay: &[SocketAddr]) -> Result<Arc<Socket>, String> {
    let first = relay.first().ok_or("the relay has no address")?;
    let ip: IpAddr = match first {
        SocketAddr::V4(_) => std::net::Ipv4Addr::UNSPECIFIED.into(),
        SocketAddr::V6(_) => std::net::Ipv6Addr::UNSPECIFIED.into(),
    };
    if let Some(current) = sockets.current(ip) {
        return Ok(current);
    }
    let wanted = Wanted { ip, on: On::UNBOUND, kind: Kind::OnDemand, relay: true };
    sockets.bind(wanted, with).ok_or_else(|| format!("no socket could be bound at {ip}"))
}

impl Place {
    /// What binding and closing the place's sockets works with now.
    fn with(&self) -> (Option<Arc<dyn crate::relay::Link>>, Option<crate::relay::direct::landed::SocketId>) {
        let relaying = self.relaying.borrow();
        (relaying.link(), relaying.relay_socket())
    }

    /// Take the connection to the relay over from the socket for where the
    /// system reaches the relay from now: another try from there
    /// goes out of the same one.
    pub(super) async fn take_over_from_here(&self) -> Result<(), TakeOver> {
        let link = self.link().ok_or_else(|| TakeOver::Gone("the connection to the relay is over".into()))?;
        let socket = self.relay_socket_here().await.map_err(TakeOver::NoSocket)?;
        link.take_over_from(&Outgoing::filtered(&socket.endpoint, socket.udp.filter())).await?;
        self.proved_on(socket.id);
        Ok(())
    }

    /// The relay stopped answering: the
    /// socket its connection was proved on gives way to a fresh one at its
    /// address, so a NAT that rebound the old one's mapping maps the new
    /// one afresh, and the connection is taken over from that. The old one
    /// carries nothing more of the connection, and lives on only while the
    /// connections dialed straight from it use it.
    pub(super) async fn take_over_from_fresh(&self) -> Result<(), TakeOver> {
        let link = self.link().ok_or_else(|| TakeOver::Gone("the connection to the relay is over".into()))?;
        let fresh = {
            let (held, relay_socket) = self.with();
            let with = With { bind: &self.bind, paths: &self.paths, link: held.as_ref(), relay_socket };
            let mut sockets = self.sockets.lock().unwrap();
            let old = relay_socket
                .and_then(|id| sockets.get(id))
                .filter(|old| sockets.current(old.local.ip()).is_some_and(|now| now.id == old.id));
            old.and_then(|old| sockets.replace(&old, &with))
        };
        let socket = match fresh {
            Some(fresh) => self.said(self.evaluated_for_the_relay(fresh).await),
            None => self.relay_socket_here().await,
        };
        let socket = socket.map_err(TakeOver::NoSocket)?;
        link.take_over_from(&Outgoing::filtered(&socket.endpoint, socket.udp.filter())).await?;
        self.proved_on(socket.id);
        Ok(())
    }

    /// The socket for the address the system reaches the relay from now:
    /// the current one there, or one bound now, once that address's
    /// interface is settled, waiting at most until the relay gives
    /// the place up; its pairs toward the relay evaluated, and one holding
    /// the send rule. `Err`: none, why said once until one is.
    pub(super) async fn relay_socket_here(&self) -> Result<Arc<Socket>, String> {
        let found = match self.relay_socket_now().await {
            Ok(socket) => self.evaluated_for_the_relay(socket).await,
            Err(why) => Err(why),
        };
        self.said(found)
    }

    /// Say once that the place has no socket for the relay, for what
    /// `found` says, until it has one again: `found`.
    fn said(&self, found: Result<Arc<Socket>, String>) -> Result<Arc<Socket>, String> {
        match &found {
            Ok(_) => self.has_socket(),
            Err(why) => self.no_socket(why),
        }
        found
    }

    /// `socket`, its pairs toward the relay's addresses evaluated before a
    /// connection's first send from it: what the place
    /// reached it at, and the address it is reached at now. `Err`: the send
    /// rule fails for every one, and nothing goes toward the relay until a
    /// look finds one that holds.
    async fn evaluated_for_the_relay(&self, socket: Arc<Socket>) -> Result<Arc<Socket>, String> {
        let toward: Vec<std::net::IpAddr> = self.relay_toward().iter().map(SocketAddr::ip).collect();
        if socket.udp.filter().evaluate(&toward).await {
            return Ok(socket);
        }
        Err(format!("no way to the relay from {} holds the send rule", socket.local.ip()))
    }

    /// Where the relay is: the address it is reached at now, then those it
    /// was first found at.
    fn relay_toward(&self) -> Vec<SocketAddr> {
        let now = self.link().and_then(|link| link.relay_address());
        now.into_iter().chain(self.relay_addresses.iter().copied()).collect()
    }

    async fn relay_socket_now(&self) -> Result<Arc<Socket>, String> {
        if self.looks.snapshot().borrow().as_ref().is_some_and(|snapshot| snapshot.unreadable) {
            let (link, relay_socket) = self.with();
            let with = With { bind: &self.bind, paths: &self.paths, link: link.as_ref(), relay_socket };
            return unbound_for(&mut self.sockets.lock().unwrap(), &with, &self.relay_toward());
        }
        let own = self.paths.own();
        let source =
            self.relay_toward().into_iter().find_map(|to| own.source_toward(to)).ok_or("no route to the relay")?;
        let by = self.link().map_or_else(tokio::time::Instant::now, |link| link.kept_until());
        let snapshot =
            tokio::time::timeout_at(by, self.settled_at(source)).await.map_err(|_| "its network never settled")??;
        let (link, relay_socket) = self.with();
        let with = With { bind: &self.bind, paths: &self.paths, link: link.as_ref(), relay_socket };
        let mut sockets = self.sockets.lock().unwrap();
        if let Some(current) = sockets.current(source) {
            return Ok(current);
        }
        let wanted = wanted_at(&snapshot, source, true).ok_or_else(|| format!("{source} isn't preferred"))?;
        sockets.bind(wanted, &with).ok_or_else(|| format!("none could be bound at {source}"))
    }

    /// The latest snapshot once the interface holding `ip` is settled.
    /// `Err`: no interface holds it.
    async fn settled_at(&self, ip: IpAddr) -> Result<Arc<Snapshot>, String> {
        let mut snapshots = self.looks.snapshot();
        let settled = snapshots.wait_for(|snapshot| {
            let holding = snapshot.as_ref().map(|snapshot| snapshot.holding(ip).map(|tracked| tracked.settled));
            holding != Some(Some(false))
        });
        let snapshot = settled.await.map_err(|_| "the networks are looked at no more")?.clone();
        let snapshot = snapshot.ok_or("the networks were never looked at")?;
        if snapshot.holding(ip).is_none() {
            return Err(format!("{ip} isn't an address of this machine's now"));
        }
        Ok(snapshot)
    }

    /// The socket a probe to `to` goes out of: the current one for
    /// the address the system reaches `to` from, bound now on demand where
    /// the place has none, the look then asked for telling it. None to
    /// this machine's own address (other than loopback, where the relay
    /// says another machine may be: `crate::relay::direct::probed`), nor
    /// where no settled interface holds that address preferred.
    pub(super) fn socket_toward(&self, to: SocketAddr) -> Option<Arc<Socket>> {
        let source = self.paths.own().source_toward(to)?;
        let to_ip = to.ip().to_canonical();
        if source == to_ip && !to_ip.is_loopback() {
            return None;
        }
        let (link, relay_socket) = self.with();
        let mut sockets = self.sockets.lock().unwrap();
        if let Some(current) = sockets.current(source) {
            return Some(current);
        }
        let snapshot = self.looks.snapshot().borrow().clone()?;
        let Some(wanted) = wanted_at(&snapshot, source, false) else {
            sockets.bind_once_settled(source);
            return None;
        };
        let with = With { bind: &self.bind, paths: &self.paths, link: link.as_ref(), relay_socket };
        let bound = sockets.bind(wanted, &with)?;
        drop(sockets);
        drop(self.looks.look_now_for(self.looks.done()));
        Some(bound)
    }

    /// No socket could be had for the relay, for `why`: said once, until
    /// one is.
    fn no_socket(&self, why: &str) {
        if !self.said_no_socket.swap(true, Ordering::AcqRel) {
            let host = self.relay.host();
            self.say(format!("yori: no socket to reach the relay {host} from on this network ({why}): trying again"));
        }
    }

    /// A socket for the relay was had again after none could be.
    fn has_socket(&self) {
        if self.said_no_socket.swap(false, Ordering::AcqRel) {
            self.say(format!("yori: a socket to reach the relay {} from again", self.relay.host()));
        }
    }

    pub(super) fn say(&self, line: String) {
        if let Some(log) = &self.log {
            log(line);
        }
    }

    /// A socket for a connection dialed straight to where `proof` says a
    /// pong came from, at the machine with the key `peer`, out of the
    /// place's socket the pong landed on, which its ping left from: one
    /// replaced since goes on while open, and a closed one refuses the move, as
    /// one whose pair the send rule no longer holds for does. Refused too
    /// while connections to another machine go there.
    pub(crate) fn straight(self: &Arc<Self>, proof: Proof, peer: PublicKey) -> Result<StraightSocket, String> {
        let to = proof.from;
        let socket = self.sockets.lock().unwrap().get(proof.landed.socket);
        let socket = socket.ok_or_else(|| format!("the socket that proved the path to {to} is closed"))?;
        if !socket.udp.filter().holds(Pair::new(socket.local.ip(), to.ip())) {
            return Err(format!("the path to {to} no longer goes by the route its socket's address is on"));
        }
        let made = self.paths.straight(to, peer);
        let (tag, heard) = made.ok_or_else(|| format!("{to} is another machine's path"))?;
        Ok(StraightSocket::new(self.clone(), socket, to, tag, heard))
    }
}
