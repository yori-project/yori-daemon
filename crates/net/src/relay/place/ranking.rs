//! How many sockets a dialer's place keeps open, and which stay when it
//! has the most: at most [`MOST`],
//! ranked in one total order. The relay's socket first; then sockets on
//! interfaces with a default route, by the route's metric, then interface
//! index, then address; then sockets bound on demand on interfaces without
//! one, by interface index, then address; ties broken by the current
//! socket first, then by socket number.
//!
//! At the cap a new socket displaces only a socket ranked strictly lower
//! that carries no flow; with none such it isn't bound. The relay's socket
//! alone may displace one that carries flows: the lowest-ranked. The order
//! being one and total, no two sockets displace each other in turn.

use crate::relay::direct::landed::SocketId;
use std::cmp::Ordering;
use std::net::IpAddr;

/// The most sockets a place keeps open.
pub(crate) const MOST: usize = 16;

/// Why a socket was bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// On an interface with a default route, of this metric.
    Eager { metric: u32 },
    /// For a flow, on an interface without one.
    OnDemand,
}

/// Where a socket stands in the order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rank {
    /// It carries the place's connection to the relay, or is bound to.
    pub relay: bool,
    pub kind: Kind,
    pub index: u32,
    pub address: IpAddr,
    /// It is the current socket for its address.
    pub current: bool,
    pub number: SocketId,
}

impl Rank {
    /// Lower comes first.
    fn key(&self) -> (bool, u8, u32, u32, IpAddr, bool, SocketId) {
        let (kind, metric) = match self.kind {
            Kind::Eager { metric } => (0, metric),
            Kind::OnDemand => (1, 0),
        };
        (!self.relay, kind, metric, self.index, self.address, !self.current, self.number)
    }
}

impl Ord for Rank {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key().cmp(&other.key())
    }
}

impl PartialOrd for Rank {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// An open socket, as the cap weighs it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ranked {
    pub rank: Rank,
    /// The connection to the relay or a connection dialed straight goes
    /// out of it.
    pub carries: bool,
}

/// Whether a socket ranked `new` may be bound among `open`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Room {
    /// There is room.
    Free,
    /// Once the socket numbered so is closed: its flows, if it has any,
    /// end as on its network ending.
    Displacing(SocketId),
    /// None: it isn't bound.
    Full,
}

pub(crate) fn room_for(open: &[Ranked], new: &Rank) -> Room {
    if open.len() < MOST {
        return Room::Free;
    }
    let lowest = if new.relay {
        open.iter().max_by_key(|ranked| ranked.rank)
    } else {
        let idle = open.iter().filter(|ranked| !ranked.carries && ranked.rank > *new);
        idle.max_by_key(|ranked| ranked.rank)
    };
    lowest.map_or(Room::Full, |lowest| Room::Displacing(lowest.rank.number))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eager(n: u8, metric: u32, number: u32) -> Rank {
        Rank {
            relay: false,
            kind: Kind::Eager { metric },
            index: 2,
            address: IpAddr::from([192, 0, 2, n]),
            current: true,
            number: SocketId(number),
        }
    }

    fn on_demand(n: u8, number: u32) -> Rank {
        Rank { kind: Kind::OnDemand, index: 7, address: IpAddr::from([198, 51, 100, n]), ..eager(n, 0, number) }
    }

    fn full_of(ranks: impl Iterator<Item = Rank>, carries: bool) -> Vec<Ranked> {
        ranks.map(|rank| Ranked { rank, carries }).collect()
    }

    #[test]
    fn the_order_is_the_relays_then_eager_by_metric_then_on_demand_ties_by_the_current_then_the_number() {
        let relay = Rank { relay: true, ..on_demand(9, 50) };
        let (low_metric, high_metric) = (eager(5, 100, 1), eager(1, 600, 2));
        let older = Rank { current: false, number: SocketId(0), ..eager(5, 100, 3) };
        let other_number = Rank { current: false, number: SocketId(9), ..older };
        let mut ranks = vec![on_demand(1, 4), other_number, high_metric, older, relay, low_metric];
        ranks.sort();
        assert_eq!(ranks, [relay, low_metric, older, other_number, high_metric, on_demand(1, 4)]);
    }

    #[test]
    fn below_the_cap_there_is_room_and_at_it_only_a_lower_socket_carrying_nothing_is_displaced() {
        let some = full_of((0..MOST as u8 - 1).map(|n| eager(n, 100, u32::from(n))), true);
        assert_eq!(room_for(&some, &on_demand(1, 99)), Room::Free);
        let full = full_of((0..MOST as u8).map(|n| eager(n, 100, u32::from(n))), true);
        assert_eq!(room_for(&full, &on_demand(1, 99)), Room::Full, "every socket carries a flow");
        let mut idle = full.clone();
        idle[3].carries = false;
        idle[9].carries = false;
        assert_eq!(room_for(&idle, &eager(200, 50, 99)), Room::Displacing(SocketId(9)), "the lowest idle one");
        assert_eq!(room_for(&idle, &on_demand(1, 99)), Room::Full, "none ranked lower than it");
    }

    #[test]
    fn the_relays_socket_displaces_the_lowest_even_with_flows_and_is_never_displaced() {
        let mut full = full_of((0..MOST as u8 - 1).map(|n| eager(n, 100, u32::from(n))), true);
        let relay = Rank { relay: true, ..eager(77, 900, 77) };
        full.push(Ranked { rank: relay, carries: true });
        let fresh_relay = Rank { relay: true, current: false, ..eager(78, 900, 78) };
        assert_eq!(room_for(&full, &fresh_relay), Room::Displacing(SocketId(14)));
        for ranked in &mut full {
            ranked.carries = false;
        }
        assert_eq!(room_for(&full, &eager(0, 1, 99)), Room::Displacing(SocketId(14)), "never the relay's");
    }

    #[test]
    fn over_many_looks_no_two_sockets_displace_each_other_in_turn() {
        // More addresses than the cap, each asking for a socket at every
        // look as a place's eager binding does, some carrying flows: after
        // the first look nothing displaces anything again.
        let candidates: Vec<Rank> =
            (0..MOST as u8 + 8).map(|n| eager(n, u32::from(n % 3) * 100, 1000 - u32::from(n))).collect();
        let carries = |rank: &Rank| rank.number.0.is_multiple_of(3);
        let mut open: Vec<Ranked> = Vec::new();
        let mut displacements: Vec<(SocketId, SocketId)> = Vec::new();
        for look in 0..50 {
            let mut displaced = 0;
            for new in &candidates {
                if open.iter().any(|ranked| ranked.rank == *new) {
                    continue;
                }
                match room_for(&open, new) {
                    Room::Free => {}
                    Room::Displacing(gone) => {
                        displaced += 1;
                        assert!(!displacements.contains(&(gone, new.number)), "displaced each other in turn");
                        displacements.push((new.number, gone));
                        open.retain(|ranked| ranked.rank.number != gone);
                    }
                    Room::Full => continue,
                }
                open.push(Ranked { rank: *new, carries: carries(new) });
            }
            assert!(open.len() <= MOST);
            assert!(look < 2 || displaced == 0, "look {look} displaced {displaced}");
        }
    }
}
