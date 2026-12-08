//! An interface's addresses across looks: an address missing from one look is
//! noted, and has left only when it is still missing at a look `network_quiet`
//! or more later; one found again before has never gone. An address that turns
//! tentative (duplicate address detection, after a carrier change) is neither
//! missing nor new: it stays, in that state. At most [`ADDRESSES`] are
//! held for one interface.

use super::reading::{Address, AddressState};
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// The most addresses held for one interface; past it, the interface
/// isn't tracked.
pub(crate) const ADDRESSES: usize = 16;

/// An address an interface holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Held {
    pub ip: IpAddr,
    pub state: AddressState,
    /// The port a test's listed address is told at.
    pub port: Option<u16>,
    /// When a look first found it missing, while it has been since.
    missing_since: Option<Instant>,
}

impl Held {
    /// Held as `read`, present now.
    pub(crate) fn present(read: &Address) -> Held {
        Held { ip: read.ip.to_canonical(), state: read.state, port: read.port, missing_since: None }
    }
}

/// `held` as of a look at `now` that read `read` (the addresses of its
/// interface): those still there take their state now, the new ones join,
/// and those missing `quiet` or more have left. Whether anything changed
/// that the snapshot shows (an address joining or leaving, a state).
pub(crate) fn update(held: &mut Vec<Held>, read: &[&Address], now: Instant, quiet: Duration) -> bool {
    let mut changed = false;
    held.retain_mut(|address| {
        let found = read.iter().find(|read| read.ip.to_canonical() == address.ip);
        let Some(found) = found else {
            let since = *address.missing_since.get_or_insert(now);
            let left = now.saturating_duration_since(since) >= quiet;
            changed |= left;
            return !left;
        };
        changed |= address.state != found.state || address.port != found.port;
        (address.state, address.port, address.missing_since) = (found.state, found.port, None);
        true
    });
    for new in read {
        if !held.iter().any(|address| address.ip == new.ip.to_canonical()) {
            held.push(Held::present(new));
            changed = true;
        }
    }
    changed
}

/// When the next of `held`'s missing addresses has left, if one is
/// missing.
pub(crate) fn leaves(held: &[Held], quiet: Duration) -> Option<Instant> {
    held.iter().filter_map(|address| address.missing_since).min().map(|since| since + quiet)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relay::direct::system_networks::reading::AddressState::{Preferred, Tentative};

    const QUIET: Duration = Duration::from_millis(500);

    fn address(last: u8, state: AddressState) -> Address {
        Address { index: 2, ip: IpAddr::from([192, 0, 2, last]), prefix: 24, state, port: None }
    }

    fn ips(held: &[Held]) -> Vec<(IpAddr, AddressState)> {
        held.iter().map(|held| (held.ip, held.state)).collect()
    }

    #[test]
    fn an_address_missing_has_left_only_once_still_missing_a_quiet_time_later() {
        let start = Instant::now();
        let (one, two) = (address(1, Preferred), address(2, Preferred));
        let mut held = Vec::new();
        update(&mut held, &[&one, &two], start, QUIET);
        assert!(!update(&mut held, &[&one], start + Duration::from_millis(100), QUIET), "missing is no change");
        assert_eq!(leaves(&held, QUIET), Some(start + Duration::from_millis(600)));
        // Found again before: it never went.
        update(&mut held, &[&one, &two], start + Duration::from_millis(300), QUIET);
        assert_eq!((ips(&held).len(), leaves(&held, QUIET)), (2, None));
        update(&mut held, &[&one], start + Duration::from_millis(400), QUIET);
        assert!(update(&mut held, &[&one], start + Duration::from_millis(900), QUIET), "it has left");
        assert_eq!(ips(&held), [(one.ip, Preferred)]);
    }

    #[test]
    fn an_address_turning_tentative_is_neither_missing_nor_new() {
        let start = Instant::now();
        let mut held = Vec::new();
        update(&mut held, &[&address(1, Preferred)], start, QUIET);
        assert!(update(&mut held, &[&address(1, Tentative)], start + QUIET * 2, QUIET), "its state shows");
        assert_eq!(ips(&held), [(IpAddr::from([192, 0, 2, 1]), Tentative)]);
        assert_eq!(leaves(&held, QUIET), None);
    }
}
