//! macOS: the interfaces' list (`getifaddrs`): every interface, by its
//! link-layer entry, with the time of its last change (`ifi_lastchange`,
//! which a check on a Mac confirmed moves with the carrier), and its addresses,
//! each IPv6 one with its flags (`SIOCGIFAFLAG_IN6`: tentative, duplicated,
//! deprecated). And two dumps of the routing table (`sysctl`): its default
//! routes, an interface's own scoped one too (each interface keeps one for its
//! gateway, whether or not it carries the machine's traffic: the unscoped ones
//! rank first), and its link-layer entries (`RTF_LLINFO`), where the routers'
//! hardware addresses are. A link-layer entry counts as confirmed when it
//! is permanent, or, for IPv4, refreshed within [`CONFIRMED_WITHIN`] by
//! its expiry and the system's `max_age` (check M1, M3). Bridges' and
//! bonds' member links aren't read.
//!
//! The routing messages' layouts are written here rather than taken from
//! the system's headers, so that they are read the same, and tested, on
//! every system; on macOS they are checked against the headers' as it is
//! built.

use crate::relay::direct::system_networks::reading::{DefaultRoute, Hardware, Neighbour};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

// Message types (`RTM_*`).
const GET: u8 = 0x4;

// Which addresses follow a header (`RTA_*`), by their bit's number.
const DESTINATION: usize = 0;
const GATEWAY: usize = 1;
const NETMASK: usize = 2;
const ADDRESSES: usize = 8;

// Route flags (`RTF_*`).
const UP: i32 = 0x1;
const INTERFACE_SCOPE: i32 = 0x100_0000;

// Address families (`AF_*`).
const INET: u8 = 2;
const LINK: u8 = 18;
const INET6: u8 = 30;

/// How many bytes a route's header is before its addresses.
const ROUTE_HEADER: usize = 92;

/// Where each field read is in a route's header.
const ROUTE_INDEX: usize = 4;
const ROUTE_FLAGS: usize = 8;
const ROUTE_BITS: usize = 12;
const ROUTE_EXPIRE: usize = 48;

/// Where a link-layer address's fields are (`sockaddr_dl`).
const LINK_NAME_LEN: usize = 5;
const LINK_ADDRESS_LEN: usize = 6;
const LINK_DATA: usize = 8;

/// How recently an IPv4 link-layer entry was refreshed to count as
/// confirmed now: a look's farthest apart.
const CONFIRMED_WITHIN: i64 = 5;

// The layouts as macOS's headers have them.
#[cfg(target_os = "macos")]
const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<libc::rt_msghdr>() == ROUTE_HEADER);
    assert!(offset_of!(libc::rt_msghdr, rtm_index) == ROUTE_INDEX);
    assert!(offset_of!(libc::rt_msghdr, rtm_flags) == ROUTE_FLAGS);
    assert!(offset_of!(libc::rt_msghdr, rtm_addrs) == ROUTE_BITS);
    assert!(offset_of!(libc::rt_msghdr, rtm_rmx) + offset_of!(libc::rt_metrics, rmx_expire) == ROUTE_EXPIRE);
    assert!(libc::RTF_IFSCOPE == INTERFACE_SCOPE && libc::RTF_UP == UP);
    assert!(libc::RTM_GET as u8 == GET);
    assert!(libc::AF_LINK as u8 == LINK && libc::AF_INET6 as u8 == INET6);
};

/// The default routes in a dump of the routing table: unscoped ones at
/// metric 0, an interface's own scoped one at 1.
pub(super) fn defaults(bytes: &[u8]) -> Vec<DefaultRoute> {
    messages(bytes).filter(|(kind, _)| *kind == GET).filter_map(|(_, message)| default_route(message)).collect()
}

/// The link-layer entries in a dump of them, `now` and `max_age` saying
/// which are confirmed (calendar seconds).
pub(super) fn neighbours(bytes: &[u8], now: i64, max_age: i64) -> Vec<Neighbour> {
    let entries = messages(bytes).filter(|(kind, _)| *kind == GET);
    entries.filter_map(|(_, message)| neighbour(message, now, max_age)).collect()
}

/// Each message in `bytes`: its type, and the whole of it.
fn messages(bytes: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let header = bytes.get(at..at + 4)?;
        let len = usize::from(u16::from_ne_bytes([header[0], header[1]]));
        let message = bytes.get(at..at + len).filter(|_| len >= 4)?;
        at += len;
        Some((header[3], message))
    })
}

/// The default route a route message is, if it is one that is up.
fn default_route(message: &[u8]) -> Option<DefaultRoute> {
    let index = u32::from(u16_at(message, ROUTE_INDEX)?);
    let flags = i32_at(message, ROUTE_FLAGS)?;
    if flags & UP == 0 {
        return None;
    }
    let found = addresses(i32_at(message, ROUTE_BITS)?, message.get(ROUTE_HEADER..)?);
    if !inet(found[DESTINATION]?)?.is_unspecified() || !found[NETMASK].is_none_or(is_empty_mask) {
        return None;
    }
    let gateway = found[GATEWAY].and_then(inet);
    let metric = u32::from(flags & INTERFACE_SCOPE != 0);
    Some(DefaultRoute { index, gateway, metric })
}

/// The neighbour a link-layer entry is, if it holds a hardware address.
fn neighbour(message: &[u8], now: i64, max_age: i64) -> Option<Neighbour> {
    let index = u32::from(u16_at(message, ROUTE_INDEX)?);
    let found = addresses(i32_at(message, ROUTE_BITS)?, message.get(ROUTE_HEADER..)?);
    let ip = inet(found[DESTINATION]?)?;
    let hardware = link_address(found[GATEWAY]?)?;
    let expire = i64::from(i32_at(message, ROUTE_EXPIRE)?);
    let refreshed_lately = ip.is_ipv4() && expire - max_age >= now - CONFIRMED_WITHIN;
    Some(Neighbour { index, ip, hardware, confirmed: expire == 0 || refreshed_lately })
}

/// The hardware address in a link-layer socket address (`sockaddr_dl`).
fn link_address(address: &[u8]) -> Option<Hardware> {
    if *address.get(1)? != LINK {
        return None;
    }
    let (name, len) = (usize::from(*address.get(LINK_NAME_LEN)?), usize::from(*address.get(LINK_ADDRESS_LEN)?));
    Hardware::of(address.get(LINK_DATA + name..LINK_DATA + name + len)?)
}

/// The addresses `bits` names in `bytes`, by their bit's number.
fn addresses(bits: i32, bytes: &[u8]) -> [Option<&[u8]>; ADDRESSES] {
    let mut found = [None; ADDRESSES];
    let mut at = 0;
    for (number, slot) in found.iter_mut().enumerate() {
        if bits & (1 << number) == 0 {
            continue;
        }
        let Some(&len) = bytes.get(at) else { break };
        let len = usize::from(len);
        *slot = bytes.get(at..at + len);
        // An empty one still takes four bytes.
        at += len.max(1).next_multiple_of(4);
    }
    found
}

/// The IP address in a socket address (`sockaddr_in`, `sockaddr_in6`).
fn inet(address: &[u8]) -> Option<IpAddr> {
    match *address.get(1)? {
        INET => Some(Ipv4Addr::from(<[u8; 4]>::try_from(address.get(4..8)?).unwrap()).into()),
        INET6 => Some(Ipv6Addr::from(<[u8; 16]>::try_from(address.get(8..24)?).unwrap()).into()),
        _ => None,
    }
}

/// How many leading bits a netmask (a `sockaddr_in` or `sockaddr_in6`,
/// `mask` its bytes) selects, for an address of the family `v6` says:
/// the system may cut a mask short after its last byte that isn't zero,
/// so a byte missing is none.
pub(super) fn prefix_of(mask: &[u8], v6: bool) -> u8 {
    let (from, len) = if v6 { (8, 16) } else { (4, 4) };
    let bytes = mask.iter().skip(from).take(len);
    let mut bits = 0;
    for byte in bytes {
        bits += byte.leading_ones() as u8;
        if *byte != 0xff {
            break;
        }
    }
    bits
}

/// Whether a mask selects nothing: the system cuts a mask short after
/// its last byte that isn't zero, so an empty one may hold no address.
fn is_empty_mask(mask: &[u8]) -> bool {
    mask.iter().skip(2).all(|byte| *byte == 0)
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_ne_bytes(bytes.get(at..at + 2)?.try_into().unwrap()))
}

fn i32_at(bytes: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_ne_bytes(bytes.get(at..at + 4)?.try_into().unwrap()))
}

#[cfg(target_os = "macos")]
mod system;
#[cfg(target_os = "macos")]
pub(super) use system::read;

#[cfg(test)]
mod tests;
