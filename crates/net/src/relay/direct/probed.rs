//! Which of the other end's addresses a connection may take or probe: an
//! address one machine could have, and of those only the ones another machine
//! anywhere could reach, or only this host or this link reaches where the relay
//! is reached there too.

use crate::relay::stable::is_stable;
use std::net::SocketAddr;

/// Whether `address` can be an address of the other end's: never one of
/// the stable addresses quinn is given, nor one no single machine has.
pub(crate) fn usable(address: SocketAddr) -> bool {
    let ip = address.ip().to_canonical();
    let broadcast = matches!(ip, std::net::IpAddr::V4(v4) if v4.is_broadcast());
    !is_stable(address) && address.port() != 0 && !ip.is_unspecified() && !ip.is_multicast() && !broadcast
}

/// Whether `address` may be probed, for a connection whose relay is at
/// `relay`: one another machine anywhere could reach ([`dialable`]); or
/// one only this host or this link reaches (loopback, link-local), when
/// the relay is reached on this host or link too, so the other machine
/// may well be. A machine behind a relay elsewhere never has this end
/// probe its own loopback ports or its link's neighbours.
pub(crate) fn may_probe(address: SocketAddr, relay: Option<std::net::IpAddr>) -> bool {
    let together = || Near::of(address.ip()).is_some_and(|near| relay.and_then(Near::of) == Some(near));
    usable(address) && (dialable(address) || together())
}

/// What reaches an address that only some machines reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Near {
    /// Loopback: this host.
    Host,
    /// Link-local: this link.
    Link,
}

impl Near {
    fn of(ip: std::net::IpAddr) -> Option<Near> {
        match ip.to_canonical() {
            std::net::IpAddr::V4(v4) if v4.is_loopback() => Some(Near::Host),
            std::net::IpAddr::V6(v6) if v6.is_loopback() => Some(Near::Host),
            std::net::IpAddr::V4(v4) if v4.is_link_local() => Some(Near::Link),
            std::net::IpAddr::V6(v6) if v6.is_unicast_link_local() => Some(Near::Link),
            _ => None,
        }
    }
}

/// Whether another machine, anywhere, could reach the other end at
/// `address`, as it told: [`usable`], and none of the addresses only this
/// machine or its own link has (loopback, link-local).
pub(crate) fn dialable(address: SocketAddr) -> bool {
    usable(address) && super::own::reachable(address.ip().to_canonical())
}
