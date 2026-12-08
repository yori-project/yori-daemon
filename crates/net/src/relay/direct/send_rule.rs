//! The send rule: one
//! check on a (local address, destination) pair, the same for every flow
//! at both ends. It holds when
//!
//! 1. the local address is still on the machine, as the process's latest
//!    snapshot says, and for a dialer's socket on its interface in the
//!    socket's epoch ([`Kept`]);
//! 2. the route the system would use for new traffic to the destination
//!    leaves by that address's interface; and
//! 3. the route a packet from that address takes there leaves by that
//!    interface too.
//!
//! Another address of the same interface being the one the system prefers
//! doesn't fail it. A destination the system delivers on this
//! machine (a relay on this host) is reached without leaving it, so check
//! 3 holds there whatever interface the delivery names
//! ([`Routes::leaves_by`]). It is decided here, from what a look read
//! and the routes it asked ([`Routes`]); each socket's [`super::pair_filter`]
//! keeps its answers between looks, and keeps a pair's last answer through
//! a look whose route lookup the system didn't answer.

use super::system_networks::routes::Routes;
use super::system_networks::snapshot::Snapshot;
use crate::relay::place::socket::On;
use std::net::IpAddr;

/// A local address and a destination, each canonical (an IPv4 address
/// mapped into IPv6 read as IPv4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Pair {
    pub from: IpAddr,
    pub to: IpAddr,
}

impl Pair {
    pub(crate) fn new(from: IpAddr, to: IpAddr) -> Pair {
        Pair { from: from.to_canonical(), to: to.to_canonical() }
    }
}

/// Where a pair's local address must still be, for check 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    /// A dialer's socket's: on its interface, in its epoch.
    Epoch(On),
    /// A listener's: on the machine, on whichever interface holds it now.
    /// The listener's paths outlive a move under them while the rule
    /// holds, and its pairs are shared by every flow on them (an old
    /// relay transport and its take-over's), so no flow's first interface
    /// is the pair's.
    OnTheMachine,
}

/// Whether the rule holds for `pair`, its local address kept as `kept`, on
/// a machine whose networks `snapshot` has and whose routes `routes`
/// answers: `None` when check 3's lookup went unanswered, so nothing is
/// decided. Blocks (it asks the routes).
pub(crate) fn holds(snapshot: &Snapshot, pair: Pair, kept: Kept, routes: &dyn Routes) -> Option<bool> {
    let Some(holding) = snapshot.holding(pair.from) else { return Some(false) };
    let index = holding.index;
    if let Kept::Epoch(on) = kept
        && (on.index != index || on.epoch != holding.epoch)
    {
        return Some(false);
    }
    let toward = routes.toward(pair.to).and_then(|source| snapshot.holding(source)).map(|tracked| tracked.index);
    if toward != Some(index) {
        return Some(false);
    }
    routes.leaves_by(pair.from, index, pair.to)
}

#[cfg(test)]
mod tests;
