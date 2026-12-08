//! What a listener's one socket is to the upkeep of the connections that
//! came through its relay, and to the process's looks at its networks:
//! every probe goes out of it,
//! by its pair filter; its relay source says what network its connection
//! to the relay is on; and a path whose pair the send rule fails for is
//! silenced there, the dialer, hearing nothing, moving it back to the
//! relay.

use super::{ListenSocket, Over};
use crate::relay::Link;
use crate::relay::direct::beneath::{Beneath, RelayFlow};
use crate::relay::direct::exchange::ToldSocket;
use crate::relay::direct::landed::{Landed, SocketId};
use crate::relay::direct::pair_filter::PairFilter;
use crate::relay::direct::paths::Paths;
use crate::relay::direct::paths::sending::Pinging;
use crate::relay::direct::prober::Proof;
use crate::relay::direct::send_rule::Pair;
use crate::relay::direct::system_networks::snapshot::{Snapshot, Tracked};
use crate::relay::place::socket::On;
use std::net::SocketAddr;
use std::sync::Arc;

/// The listener's relay source: the local
/// address its connection to the relay goes out from, with that address's
/// interface and epoch as a look found them. Read from where the transport
/// connection sending now was heard, or over TCP from the TCP socket's own
/// address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RelaySource {
    ip: std::net::IpAddr,
    on: On,
}

impl Beneath for ListenSocket {
    fn paths(&self) -> &Arc<Paths> {
        &self.paths
    }

    /// From where the system sends there, as the last look found: none
    /// goes before a look has.
    fn pinging_toward(&self, to: SocketAddr) -> Option<Pinging> {
        let source = self.filter().source_toward(to.ip())?;
        self.pinging(Some(source))
    }

    /// From the address the path's pong landed on.
    fn pinging_from(&self, landed: Landed) -> Option<Pinging> {
        self.pinging(landed.on)
    }

    fn public(&self) -> Option<SocketAddr> {
        self.link().filter(|link| link.over() == Over::Udp).and_then(|link| link.public_address())
    }

    fn relay_at(&self) -> Option<SocketAddr> {
        self.link().and_then(|link| link.relay_address())
    }

    /// The connection to the relay, from its relay source.
    fn relay_flow(&self) -> Option<RelayFlow> {
        let source = self.relay_source.lock().unwrap().map(|source| source.ip)?;
        let link = self.link()?;
        let pair = Pair::new(source, link.relay_address()?.ip());
        let cut = self.udp.local_addr().ok().and_then(|local| RelayFlow::cut_over_tcp(&link, local));
        Some(RelayFlow { pair, filter: self.filter().clone(), cut })
    }

    /// The relay source's interface took another epoch or is gone, or its
    /// address left: the connection to the relay is taken over from
    /// the listener's one socket, and over TCP closed at once first.
    fn looked(&self, snapshot: &Snapshot) -> bool {
        let Some(link) = self.link() else {
            *self.relay_source.lock().unwrap() = None;
            return false;
        };
        let mut source = self.relay_source.lock().unwrap();
        if let Some(heard) = self.relay_heard_on(link.as_ref())
            && source.is_none_or(|known| known.ip != heard)
        {
            let on = |tracked: &Tracked| On { index: tracked.index, epoch: tracked.epoch };
            *source = snapshot.holding(heard).map(|tracked| RelaySource { ip: heard, on: on(tracked) });
        }
        let Some(known) = *source else { return false };
        if known.is_there(snapshot) {
            return false;
        }
        *source = None;
        if link.over() == Over::Tcp
            && let Ok(local) = self.udp.local_addr()
        {
            link.cut_from(local);
        }
        true
    }

    /// Every address at its one socket, numbered 0.
    fn told(&self, snapshot: &Snapshot) -> Vec<ToldSocket> {
        let addresses = self.paths.own().told(snapshot.reached_at(self.paths.local()), self.public());
        vec![ToldSocket { socket: SocketId::default().0, addresses }]
    }

    /// Each from where the system sends there (set through pktinfo).
    fn queue_pings(&self, tos: &[SocketAddr]) {
        self.filter().queue_toward(&tos.iter().map(SocketAddr::ip).collect::<Vec<_>>());
    }

    /// The send rule failed for the pair of where the path's pong landed
    /// and where it came from.
    fn path_dead(&self, proof: &Proof) -> bool {
        proof.landed.on.is_some_and(|on| self.filter().fails(Pair::new(on, proof.from.ip())))
    }
}

impl ListenSocket {
    /// Its one socket, a probe from it sent from `source`.
    fn pinging(&self, source: Option<std::net::IpAddr>) -> Option<Pinging> {
        let local = self.udp.local_addr().ok()?;
        Some(Pinging { udp: self.gated.clone(), local, socket: SocketId::default(), source })
    }

    /// The pair filter of the listener's one socket.
    pub(in crate::relay) fn filter(&self) -> &Arc<PairFilter> {
        self.gated.filter()
    }

    /// Where the connection to the relay goes out from now: over UDP where
    /// the transport connection sending now was heard ([`Beside`]), over
    /// TCP its socket's own address.
    fn relay_heard_on(&self, link: &dyn Link) -> Option<std::net::IpAddr> {
        match link.over() {
            Over::Tcp => link.local_address().map(|local| local.ip().to_canonical()),
            Over::Udp => self.beside.heard_on(),
        }
    }
}

impl RelaySource {
    /// Whether `snapshot` still has its interface in the same epoch,
    /// holding its address.
    fn is_there(&self, snapshot: &Snapshot) -> bool {
        let tracked = snapshot.interfaces.iter().find(|tracked| tracked.index == self.on.index);
        tracked.is_some_and(|tracked| {
            tracked.epoch == self.on.epoch && tracked.addresses.iter().any(|held| held.ip == self.ip)
        })
    }
}
