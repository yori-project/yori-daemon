//! What tells one network an interface is on from another: its carrier (with
//! the devices beneath it, [`super::carrier`]), its gateways, a set for each
//! family, and its routers' hardware addresses, remembered for the rest of the
//! epoch once known. A carrier that changed, a gateway replaced (in a family's
//! set, one gone and another present) and a router whose hardware address
//! differs from the one remembered each end the epoch. A gateway added with
//! none gone joins it; one gone, or back unchanged, changes nothing; an unknown
//! hardware address is never compared.

use super::reading::{Hardware, Neighbour};
use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;

/// An epoch's fingerprint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fingerprint {
    carrier: u64,
    gateways: BTreeSet<IpAddr>,
    /// Each gateway's hardware address, once known in this epoch.
    routers: BTreeMap<IpAddr, Hardware>,
}

/// Why an epoch ended, as the log names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    Carrier,
    Gateway,
    Router,
}

impl Ended {
    /// The word the log line ends with.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Ended::Carrier => "carrier",
            Ended::Gateway => "gateway",
            Ended::Router => "router",
        }
    }
}

/// What one look read of one interface: its carrier fingerprint, its
/// gateways now (from its default routes that carry traffic), and its
/// neighbour entries.
pub(crate) struct Read<'a> {
    pub carrier: u64,
    pub gateways: &'a BTreeSet<IpAddr>,
    pub neighbours: &'a [&'a Neighbour],
}

impl Fingerprint {
    /// An epoch's fingerprint, from the look it began at: its gateways as
    /// read then, and only the routers the system holds as confirmed now,
    /// so a stale entry for the last network's router never seeds it.
    pub(crate) fn first(read: &Read<'_>) -> Fingerprint {
        let mut first =
            Fingerprint { carrier: read.carrier, gateways: read.gateways.clone(), routers: BTreeMap::new() };
        first.remember(read.neighbours.iter().filter(|neighbour| neighbour.confirmed).copied());
        first
    }

    /// Weigh a later look's `read`: why the epoch ended, or whether the
    /// fingerprint grew (a gateway joined, a router's hardware address
    /// came to be known).
    pub(crate) fn look(&mut self, read: &Read<'_>) -> Result<bool, Ended> {
        if read.carrier != self.carrier {
            return Err(Ended::Carrier);
        }
        if replaced(&self.gateways, read.gateways) {
            return Err(Ended::Gateway);
        }
        if read.neighbours.iter().any(|neighbour| self.differs(neighbour)) {
            return Err(Ended::Router);
        }
        let joined = read.gateways.difference(&self.gateways).count() > 0;
        self.gateways.extend(read.gateways.iter().copied());
        let known = self.routers.len();
        self.remember(read.neighbours.iter().copied());
        Ok(joined || self.routers.len() > known)
    }

    /// Whether `neighbour` is a gateway's whose hardware address was
    /// remembered as another.
    fn differs(&self, neighbour: &Neighbour) -> bool {
        self.routers.get(&neighbour.ip.to_canonical()).is_some_and(|known| *known != neighbour.hardware)
    }

    /// Remember the hardware address of each of `neighbours` that is a
    /// gateway's and isn't known yet.
    fn remember<'a>(&mut self, neighbours: impl Iterator<Item = &'a Neighbour>) {
        for neighbour in neighbours {
            let ip = neighbour.ip.to_canonical();
            if self.gateways.contains(&ip) {
                self.routers.entry(ip).or_insert_with(|| neighbour.hardware.clone());
            }
        }
    }
}

/// Whether, in some family, a gateway of `was` is gone in `now` and
/// another is present.
fn replaced(was: &BTreeSet<IpAddr>, now: &BTreeSet<IpAddr>) -> bool {
    [true, false].into_iter().any(|v4| {
        let of = |set: &BTreeSet<IpAddr>| set.iter().filter(|ip| ip.is_ipv4() == v4).copied().collect::<Vec<_>>();
        let (was, now) = (of(was), of(now));
        was.iter().any(|ip| !now.contains(ip)) && now.iter().any(|ip| !was.contains(ip))
    })
}
