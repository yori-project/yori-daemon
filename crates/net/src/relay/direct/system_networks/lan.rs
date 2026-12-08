//! Whether an address is on one of this machine's local networks: what a direct
//! path's "LAN" means where a machine's path is shown. The one rule for it: a
//! private address (IPv4's RFC 1918 ranges, IPv6's unique local ones) on the
//! subnet of an address one of this machine's interfaces holds. A public
//! address is never on a LAN, nor is a private one that is on no subnet here (a
//! VPN's, reached through its tunnel): those are shown as their addresses.

use super::reading::Address;
use std::net::IpAddr;

/// Whether `ip` is a private address on the subnet of one of `held`.
pub(crate) fn on_a_lan(ip: IpAddr, held: &[Address]) -> bool {
    let ip = ip.to_canonical();
    is_private(ip) && held.iter().any(|address| same_subnet(address.ip.to_canonical(), address.prefix, ip))
}

/// Every bit of `ip`: the prefix of a subnet holding only it.
pub(crate) fn whole(ip: IpAddr) -> u8 {
    match ip {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    }
}

fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private(),
        IpAddr::V6(v6) => v6.is_unique_local(),
    }
}

/// Whether `ip` is on the subnet `prefix` bits of `held` name.
fn same_subnet(held: IpAddr, prefix: u8, ip: IpAddr) -> bool {
    match (held, ip) {
        (IpAddr::V4(held), IpAddr::V4(ip)) => {
            masked(u32::from(held).into(), prefix, 32) == masked(u32::from(ip).into(), prefix, 32)
        }
        (IpAddr::V6(held), IpAddr::V6(ip)) => {
            masked(u128::from(held), prefix, 128) == masked(u128::from(ip), prefix, 128)
        }
        _ => false,
    }
}

/// The first `prefix` of an address's `bits` bits.
fn masked(address: u128, prefix: u8, bits: u32) -> u128 {
    let prefix = u32::from(prefix).min(bits);
    match prefix {
        0 => 0,
        prefix => address >> (bits - prefix),
    }
}

#[cfg(test)]
mod tests {
    use super::super::reading::AddressState;
    use super::*;

    fn held(ip: &str, prefix: u8) -> Address {
        Address { index: 2, ip: ip.parse().unwrap(), prefix, state: AddressState::Preferred, port: None }
    }

    fn lan(ip: &str, held: &[Address]) -> bool {
        on_a_lan(ip.parse().unwrap(), held)
    }

    #[test]
    fn a_private_address_on_the_subnet_of_one_held_here_is_on_a_lan_and_nothing_else_is() {
        let home = [held("192.168.1.10", 24), held("fd12:3456:789a:1::10", 64), held("100.101.102.103", 32)];
        assert!(lan("192.168.1.24", &home));
        assert!(lan("::ffff:192.168.1.24", &home), "as a dual-stack socket has it");
        assert!(lan("fd12:3456:789a:1::24", &home));
        assert!(!lan("192.168.2.24", &home), "private, but on no subnet here");
        assert!(!lan("10.0.0.5", &home), "private, but on no subnet here: a VPN's");
        assert!(!lan("100.101.102.104", &home), "a tunnel's: not private");
        assert!(!lan("203.0.113.24", &[held("203.0.113.10", 24)]), "a public subnet is never a LAN");
        assert!(!lan("192.168.1.24", &[]), "nothing held");
    }

    #[test]
    fn a_subnet_is_as_long_as_its_prefix_says() {
        assert!(lan("172.16.200.1", &[held("172.16.0.1", 16)]));
        assert!(!lan("172.17.0.1", &[held("172.16.0.1", 16)]));
        assert!(!lan("192.168.1.25", &[held("192.168.1.24", 32)]), "a listed address is a subnet of its own");
        assert!(lan("10.1.2.3", &[held("10.9.9.9", 0)]), "a /0 holds every address of its family");
        assert!(!lan("fd00::1", &[held("192.168.1.1", 0)]), "never across families");
    }
}
