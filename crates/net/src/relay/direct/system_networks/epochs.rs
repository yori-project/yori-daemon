//! The process's networks by state: what each look reads ([`Reading`]) is compared with what the
//! looks before found, one interface at a time, by its fingerprint
//! ([`Fingerprint`]). An interface is on one network for an **epoch**,
//! numbered from one counter for the process, so a number is never
//! reused, whatever an interface's index: a new interface takes the next
//! number, and so does one whose network changed (every link drop is a
//! move); one gone from the link dump is forgotten at once, its epoch
//! ended. What the system says only wakes a look: nothing here hears it.
//!
//! The first look finds the machine as it is: every interface settled,
//! nothing changed. After it, an interface whose epoch began is unsettled
//! until it settles ([`Settling`]), which bounds how often a new epoch's
//! sockets are bound and the relay taken over, not how often epochs end.
//! At most [`INTERFACES`] interfaces with addresses are tracked, those
//! with an address beyond their own link first, and [`held::ADDRESSES`]
//! addresses each; one past those holds none here, so no socket is bound
//! on it. One with no address costs only its entry.

use super::carrier;
use super::fingerprint::{Fingerprint, Read};
use super::held::{self, Held};
use super::reading::{Address, Neighbour, Reading};
use super::settle::{Settling, Waits};
use super::snapshot::{Holding, Tracked};
use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::time::Instant;

/// The most interfaces with addresses tracked.
pub(crate) const INTERFACES: usize = 64;

/// What the looks so far found.
pub(crate) struct Networks {
    waits: Waits,
    /// The last epoch number taken.
    epochs: u64,
    interfaces: BTreeMap<u32, Interface>,
    /// Whether a look has been taken.
    looked: bool,
}

/// One interface of the link dump.
struct Interface {
    name: String,
    epoch: u64,
    fingerprint: Fingerprint,
    /// Since when it has kept one fingerprint.
    kept_since: Instant,
    settling: Settling,
    held: Vec<Held>,
    /// The lowest metric of its default routes, if it carries one.
    default_route: Option<u32>,
}

/// What one look came to, besides the interfaces it leaves.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Looked {
    /// What the log says: a line for each epoch that ended because its
    /// network changed.
    pub said: Vec<String>,
    /// When the next look is due, for an interface to settle or an
    /// address to have left.
    pub due: Option<Instant>,
}

impl Networks {
    pub(crate) fn new(waits: Waits) -> Networks {
        Networks { waits, epochs: 0, interfaces: BTreeMap::new(), looked: false }
    }

    /// Take the look at `now` that read `reading`.
    pub(crate) fn look(&mut self, reading: &Reading, now: Instant) -> Looked {
        let first = !std::mem::replace(&mut self.looked, true);
        self.interfaces.retain(|index, _| reading.links.iter().any(|link| link.index == *index));
        let gateways = gateways(reading);
        let mut said = Vec::new();
        for link in &reading.links {
            let neighbours: Vec<&Neighbour> = reading.neighbours.iter().filter(|n| n.index == link.index).collect();
            let none = BTreeSet::new();
            let read = Read {
                carrier: carrier::fingerprint(&reading.links, link.index).unwrap_or(link.carrier),
                gateways: gateways.get(&link.index).unwrap_or(&none),
                neighbours: &neighbours,
            };
            let ended = self.weigh(link.index, &read, first, now);
            let interface = self.interfaces.get_mut(&link.index).expect("weighed, so known");
            if let Some(ended) = ended {
                said.push(format!("yori: the network on {} changed ({})", link.name, ended.word()));
            }
            interface.name.clone_from(&link.name);
            interface.default_route = metric(reading, link.index);
        }
        self.hold(reading, now);
        let due = self.settle(now);
        Looked { said, due }
    }

    /// The interfaces as tracked now, for the snapshot.
    pub(crate) fn tracked(&self) -> Vec<Tracked> {
        self.interfaces
            .iter()
            .map(|(index, interface)| Tracked {
                index: *index,
                epoch: interface.epoch,
                settled: interface.settling.is_settled(),
                default_route: interface.default_route,
                addresses: interface
                    .held
                    .iter()
                    .map(|held| Holding { ip: held.ip, state: held.state, port: held.port })
                    .collect(),
            })
            .collect()
    }

    /// Weigh what was `read` of the interface numbered `index` at `now`:
    /// it is new (at the first look, as found; later, an epoch of its own,
    /// unsettled), or its network is as before, grew, or changed, ending
    /// its epoch (why, returned).
    fn weigh(&mut self, index: u32, read: &Read<'_>, first: bool, now: Instant) -> Option<super::fingerprint::Ended> {
        let Some(interface) = self.interfaces.get_mut(&index) else {
            let settling = if first { Settling::settled() } else { Settling::unsettled(now) };
            self.epochs += 1;
            let interface = Interface {
                name: String::new(),
                epoch: self.epochs,
                fingerprint: Fingerprint::first(read),
                kept_since: now,
                settling,
                held: Vec::new(),
                default_route: None,
            };
            self.interfaces.insert(index, interface);
            return None;
        };
        match interface.fingerprint.look(read) {
            Ok(false) => None,
            Ok(true) => {
                interface.kept_since = now;
                None
            }
            Err(ended) => {
                self.epochs += 1;
                interface.epoch = self.epochs;
                interface.fingerprint = Fingerprint::first(read);
                interface.kept_since = now;
                interface.settling.changed(now);
                Some(ended)
            }
        }
    }

    /// Take the addresses `reading` found at `now`, within the bounds.
    fn hold(&mut self, reading: &Reading, now: Instant) {
        for (index, interface) in &mut self.interfaces {
            let read: Vec<&Address> = reading.addresses.iter().filter(|address| address.index == *index).collect();
            if read.len() > held::ADDRESSES {
                interface.held.clear();
                continue;
            }
            held::update(&mut interface.held, &read, now, self.waits.quiet);
        }
        self.hold_within_the_cap();
    }

    /// At most [`INTERFACES`] interfaces hold addresses: first those with
    /// one beyond their own link, in index order, then those with only
    /// link-local ones; the rest hold none. So a host's many interfaces
    /// with only a link-local address (a container's veths) never take the
    /// place of one another machine reaches it on (a VPN's).
    fn hold_within_the_cap(&mut self) {
        let mut holding: Vec<&mut Interface> =
            self.interfaces.values_mut().filter(|interface| !interface.held.is_empty()).collect();
        // Stable, so each kind stays in index order.
        holding.sort_by_key(|interface| interface.held.iter().all(|held| is_link_local(held.ip)));
        for interface in holding.into_iter().skip(INTERFACES) {
            interface.held.clear();
        }
    }

    /// Settle what is due by `now`: when the next look is due, for an
    /// interface to settle or an address to have left.
    fn settle(&mut self, now: Instant) -> Option<Instant> {
        let waits = self.waits;
        let mut due: Option<Instant> = None;
        for interface in self.interfaces.values_mut() {
            let has_gateway = interface.default_route.is_some();
            interface.settling.settles(now, interface.kept_since, has_gateway, waits);
            let next = [
                interface.settling.due(interface.kept_since, has_gateway, waits),
                held::leaves(&interface.held, waits.quiet),
            ];
            due = next.into_iter().flatten().chain(due).min();
        }
        due
    }
}

/// Whether `ip` reaches only its own link (IPv4's 169.254/16, IPv6's
/// fe80::/10).
fn is_link_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_unicast_link_local(),
    }
}

/// The gateways of each interface: the next hops of its default routes
/// that carry traffic.
fn gateways(reading: &Reading) -> BTreeMap<u32, BTreeSet<IpAddr>> {
    let mut gateways: BTreeMap<u32, BTreeSet<IpAddr>> = BTreeMap::new();
    for route in &reading.defaults {
        if let Some(gateway) = route.gateway {
            gateways.entry(route.index).or_default().insert(gateway.to_canonical());
        }
    }
    gateways
}

/// The lowest metric of the default routes of the interface numbered
/// `index`, if it carries one.
fn metric(reading: &Reading, index: u32) -> Option<u32> {
    reading.defaults.iter().filter(|route| route.index == index).map(|route| route.metric).min()
}

#[cfg(test)]
mod tests;
