//! The stable addresses quinn is given for what it reaches through a
//! relay: one for each machine a dialer dials there, one
//! for each dial that arrives at a listener. quinn sends to it and hears
//! from it for as long as the dial lasts, whichever way the packets go.
//!
//! They are taken from 240.0.0.0/4, which no network routes: an address
//! there never names a real machine, so a stable address and a direct one
//! can't be mistaken for each other, and a datagram that claims to come
//! from one is refused ([`is_stable`]). IPv4, so an endpoint on an IPv4
//! socket and one on an IPv6 socket can both be given one.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// The first byte of every stable address, and the bits of it that say so.
const PREFIX: u8 = 240;
const PREFIX_BITS: u8 = 0xf0;

/// How many stable addresses there are before the first is given again.
const SPACE: u32 = 1 << 24;

/// The port of every stable address: it means nothing, and can't be 0.
const PORT: u16 = 1;

/// Whether `address` is a stable address (an IPv4 address written as
/// IPv6 as itself).
pub(crate) fn is_stable(address: SocketAddr) -> bool {
    match address.ip().to_canonical() {
        IpAddr::V4(ip) => ip.octets()[0] & PREFIX_BITS == PREFIX,
        IpAddr::V6(_) => false,
    }
}

/// `address` as stable addresses are kept: an IPv4 address written as
/// IPv6 (as quinn writes one on an IPv6 socket) as itself.
pub(crate) fn canonical(address: SocketAddr) -> SocketAddr {
    SocketAddr::new(address.ip().to_canonical(), address.port())
}

/// Gives each dial a stable address of its own.
#[derive(Debug, Default)]
pub(crate) struct Stables {
    given: u32,
}

impl Stables {
    /// The next address: one not given for the [`SPACE`] before it.
    pub(crate) fn next(&mut self) -> SocketAddr {
        let [_, a, b, c] = self.given.to_be_bytes();
        self.given = (self.given + 1) % SPACE;
        SocketAddr::new(Ipv4Addr::new(PREFIX, a, b, c).into(), PORT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_stable_address_is_its_own_and_is_known_as_one() {
        let mut stables = Stables::default();
        let (first, second) = (stables.next(), stables.next());
        assert_ne!(first, second);
        assert!(is_stable(first) && is_stable(second));
        // As quinn writes it on an IPv6 socket.
        let IpAddr::V4(ip) = first.ip() else { panic!("{first}") };
        let mapped = SocketAddr::new(ip.to_ipv6_mapped().into(), first.port());
        assert!(is_stable(mapped));
        assert_eq!(canonical(mapped), first);
    }

    #[test]
    fn no_address_a_machine_can_have_is_stable() {
        for real in ["127.0.0.1:4710", "192.0.2.7:1", "239.255.255.255:9", "[::1]:4710", "[2001:db8::7]:1"] {
            assert!(!is_stable(real.parse().unwrap()), "{real}");
        }
    }

    #[test]
    fn the_addresses_start_again_only_after_all_were_given() {
        let mut stables = Stables { given: SPACE - 1 };
        let last = stables.next();
        assert_eq!(last.ip(), IpAddr::V4(Ipv4Addr::new(240, 255, 255, 255)));
        assert_eq!(stables.next().ip(), IpAddr::V4(Ipv4Addr::new(240, 0, 0, 0)));
    }
}
