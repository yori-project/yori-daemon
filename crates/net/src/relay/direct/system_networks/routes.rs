//! What the send rule asks of the system's routes, at each look (the send
//! rule's checks 2 and 3): the local address new traffic to a destination goes
//! from, and whether a packet from a given address leaves by that address's own
//! interface. The operating system answers for the process's own networks; a
//! test's listed addresses answer as a machine with only those would
//! ([`crate::relay::TEST_ADDRESSES_VAR`]).

use crate::relay::direct::own::OwnAddresses;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

/// The routes, as asked at a look. Blocks.
pub(crate) trait Routes: Send + Sync {
    /// The local address the system sends new traffic to `to` from now:
    /// `None` with no route there.
    fn toward(&self, to: IpAddr) -> Option<IpAddr>;

    /// Whether a packet from `from`, an address of the interface numbered
    /// `index`, to `to` leaves by that interface, or never leaves this
    /// machine (`to` is one of its own addresses): `None` when the system
    /// didn't answer.
    fn leaves_by(&self, from: IpAddr, index: u32, to: IpAddr) -> Option<bool>;
}

/// The operating system's routes.
pub(crate) struct SystemRoutes;

impl Routes for SystemRoutes {
    fn toward(&self, to: IpAddr) -> Option<IpAddr> {
        OwnAddresses::Found.source_toward(SocketAddr::new(to, 0))
    }

    fn leaves_by(&self, from: IpAddr, index: u32, to: IpAddr) -> Option<bool> {
        crate::platform::route_lookup::leaves_by(from, index, to)
    }
}

/// A test's listed addresses' routes: new traffic goes from the address
/// [`OwnAddresses::source_toward`] says, and a packet from any of them
/// leaves by their one interface.
pub(crate) struct ListedRoutes(pub PathBuf);

impl Routes for ListedRoutes {
    fn toward(&self, to: IpAddr) -> Option<IpAddr> {
        OwnAddresses::Listed(self.0.clone()).source_toward(SocketAddr::new(to, 0))
    }

    fn leaves_by(&self, _: IpAddr, _: u32, _: IpAddr) -> Option<bool> {
        Some(true)
    }
}

/// Routes a test gives: where new traffic to each destination goes from,
/// and the interface a packet from an address to a destination leaves by
/// where that isn't the address's own.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct GivenRoutes {
    pub toward: std::sync::Mutex<std::collections::HashMap<IpAddr, IpAddr>>,
    pub leaves_elsewhere: std::sync::Mutex<std::collections::HashSet<(IpAddr, IpAddr)>>,
    /// The system can't be asked about any packet's way out, as when its
    /// lookups time out.
    pub unanswered: std::sync::atomic::AtomicBool,
}

#[cfg(test)]
impl GivenRoutes {
    /// New traffic to `to` goes from `from`.
    pub(crate) fn sends(&self, to: IpAddr, from: IpAddr) {
        self.toward.lock().unwrap().insert(to, from);
    }

    /// A packet from `from` to `to` leaves by another interface than
    /// `from`'s (a policy by source).
    pub(crate) fn elsewhere(&self, from: IpAddr, to: IpAddr) {
        self.leaves_elsewhere.lock().unwrap().insert((from, to));
    }

    /// Whether the system can't be asked a packet's way out from now on.
    pub(crate) fn unanswered(&self, unanswered: bool) {
        self.unanswered.store(unanswered, std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(test)]
impl Routes for GivenRoutes {
    fn toward(&self, to: IpAddr) -> Option<IpAddr> {
        self.toward.lock().unwrap().get(&to).copied()
    }

    fn leaves_by(&self, from: IpAddr, _: u32, to: IpAddr) -> Option<bool> {
        if self.unanswered.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        Some(!self.leaves_elsewhere.lock().unwrap().contains(&(from, to)))
    }
}
