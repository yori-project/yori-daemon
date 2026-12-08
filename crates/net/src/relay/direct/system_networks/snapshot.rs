//! What places and the listener read of the process's networks:
//! published after each look that changed anything, numbered, with each tracked
//! interface's epoch, whether it is settled, whether it carries a default
//! route, and its addresses with their state; or that the look couldn't read
//! them, and the process goes through its relays alone until one can (the
//! owner's answer of 2026-11-24).

use super::reading::AddressState;
use crate::relay::direct::own::reachable;
use crate::relay::stable::canonical;
use std::net::{IpAddr, SocketAddr};

/// The process's networks as of one look.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Snapshot {
    /// Counts up with each snapshot published.
    pub number: u64,
    /// None while [`Snapshot::unreadable`].
    pub interfaces: Vec<Tracked>,
    /// The look couldn't read the networks: no interface is tracked, so no
    /// socket is bound to one of their addresses, nothing is told or
    /// pinged, and no direct path is taken; the relay is reached from a
    /// socket whose source the system chooses ([`Snapshot::unreadable`]).
    pub unreadable: bool,
}

/// One tracked interface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Tracked {
    pub index: u32,
    pub epoch: u64,
    pub settled: bool,
    /// The lowest metric of its default routes, if it carries one.
    pub default_route: Option<u32>,
    pub addresses: Vec<Holding>,
}

/// An address a tracked interface holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Holding {
    pub ip: IpAddr,
    pub state: AddressState,
    /// The port a test's listed address is told at.
    pub port: Option<u16>,
}

impl Snapshot {
    /// A look numbered `number` that couldn't read the networks.
    pub(crate) fn unreadable(number: u64) -> Snapshot {
        Snapshot { number, interfaces: Vec::new(), unreadable: true }
    }

    /// The interface holding `ip`.
    pub(crate) fn holding(&self, ip: IpAddr) -> Option<&Tracked> {
        let ip = ip.to_canonical();
        self.interfaces.iter().find(|tracked| tracked.addresses.iter().any(|held| held.ip == ip))
    }

    /// The addresses a socket at `local` is reached at, which this end
    /// tells: the preferred ones another machine could reach, at the
    /// socket's port; only its own, when it is bound to one; and only IPv4
    /// for a socket bound to `0.0.0.0`, which hears no other (one bound to
    /// `[::]` is dual-stack). A test's listed addresses are told as they
    /// are listed, whatever they are.
    pub(crate) fn reached_at(&self, local: SocketAddr) -> Vec<SocketAddr> {
        let local = canonical(local);
        let bound = (!local.ip().is_unspecified()).then_some(local.ip());
        let v4_only = local.is_ipv4();
        let fits = |held: &Holding| match held.port {
            Some(_) => true,
            None => {
                let family = bound.map_or(held.ip.is_ipv4() || !v4_only, |bound| held.ip == bound);
                held.state == AddressState::Preferred && reachable(held.ip) && family
            }
        };
        let held = self.interfaces.iter().flat_map(|tracked| tracked.addresses.iter());
        let told =
            held.filter(|held| fits(held)).map(|held| SocketAddr::new(held.ip, held.port.unwrap_or(local.port())));
        let mut seen = std::collections::HashSet::new();
        told.filter(|address| seen.insert(*address)).collect()
    }
}

#[cfg(test)]
impl Snapshot {
    /// A snapshot of settled interfaces with no default route, holding
    /// each of `held` (an address, and its interface's index), preferred.
    pub(crate) fn holding_each(held: &[(IpAddr, u32)]) -> Snapshot {
        let mut interfaces: Vec<Tracked> = Vec::new();
        for (ip, index) in held {
            let holding = Holding { ip: ip.to_canonical(), state: AddressState::Preferred, port: None };
            match interfaces.iter_mut().find(|tracked| tracked.index == *index) {
                Some(tracked) => tracked.addresses.push(holding),
                None => interfaces.push(Tracked {
                    index: *index,
                    epoch: u64::from(*index),
                    settled: true,
                    default_route: None,
                    addresses: vec![holding],
                }),
            }
        }
        Snapshot { number: 1, interfaces, unreadable: false }
    }
}
