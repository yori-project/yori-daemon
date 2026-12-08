//! Linux: four dumps of routing netlink (`crate::platform::netlink`), on
//! a socket of their own: the links (each one's count of carrier
//! changes, kind, master, and lower link unless it is in another
//! namespace), the addresses (tentative, deprecated or preferred), the
//! routes of every table (a default one when its destination is
//! everything, it is unicast and it isn't in the kernel's own table of
//! local addresses; with each next hop of a multipath one, and none the
//! kernel marks dead or whose link is down) and the neighbours (in a
//! state the kernel sends by, with their hardware address). A dump the
//! system changed in the middle of says so, and is asked again. The
//! neighbours alone may fail: the routers' hardware addresses are then
//! unknown for that look.

use super::super::netlink::{self, Message, attributes, ip, u32_of};
use crate::relay::direct::system_networks::reading::{
    Address, AddressState, DefaultRoute, Hardware, Link, LinkKind, Neighbour, Reading,
};
use std::io;
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::time::{Duration, Instant};

/// The fixed parts before the attributes (`ifinfomsg`, `ifaddrmsg`,
/// `rtmsg`, `ndmsg`).
const LINK: usize = 16;
const ADDRESS: usize = 8;
const ROUTE: usize = 12;
const NEIGHBOUR: usize = 12;

/// Attributes and flags the `libc` crate doesn't name.
const IFA_FLAGS: u16 = 8;
const RTNH_F_DEAD: u32 = 1;
const RTNH_F_LINKDOWN: u32 = 16;

/// The longest the kernel takes to answer one dump.
const DUMP_WITHIN: Duration = Duration::from_secs(2);

/// The longest a look's four dumps take together, whatever the kernel
/// sends meanwhile: past it the look reads nothing, as one of networks
/// that can't be read, and the next
/// look asks again.
const READ_WITHIN: Duration = Duration::from_secs(10);

/// How many times a dump is asked before giving up.
const DUMP_TRIES: usize = 8;

/// The machine's networks now.
pub(super) fn read() -> io::Result<Reading> {
    let socket = dump_socket()?;
    let until = Instant::now() + READ_WITHIN;
    reading(Dumps {
        links: dumped(&socket, until, libc::RTM_GETLINK, LINK, link),
        addresses: dumped(&socket, until, libc::RTM_GETADDR, ADDRESS, address),
        defaults: dumped(&socket, until, libc::RTM_GETROUTE, ROUTE, default_routes)
            .map(|routes| routes.into_iter().flatten().collect()),
        neighbours: dumped(&socket, until, libc::RTM_GETNEIGH, NEIGHBOUR, neighbour),
    })
}

/// What each of a look's four dumps gave, or why it gave nothing.
struct Dumps {
    links: io::Result<Vec<Link>>,
    addresses: io::Result<Vec<Address>>,
    defaults: io::Result<Vec<DefaultRoute>>,
    neighbours: io::Result<Vec<Neighbour>>,
}

/// The reading `dumps` make: none without the links, the addresses or the
/// routes; without the neighbours, one with no router's hardware address
/// known, which is never compared.
fn reading(dumps: Dumps) -> io::Result<Reading> {
    Ok(Reading {
        links: dumps.links?,
        addresses: dumps.addresses?,
        defaults: dumps.defaults?,
        neighbours: dumps.neighbours.unwrap_or_default(),
    })
}

/// A routing netlink socket of its own, whose dumps time out.
fn dump_socket() -> io::Result<OwnedFd> {
    let socket = netlink::bound(0, 0)?;
    let within = libc::timeval { tv_sec: DUMP_WITHIN.as_secs() as _, tv_usec: 0 };
    let size = std::mem::size_of::<libc::timeval>() as libc::socklen_t;
    // SAFETY: `within` is a `timeval` of `size` bytes, alive for the call.
    let set = unsafe {
        libc::setsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVTIMEO, (&raw const within).cast(), size)
    };
    if set < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(socket)
}

/// Everything a dump of `kind` (whose request's fixed part is `fixed`
/// bytes of zero, every family) gives by `until`, each message read by
/// `read`.
fn dumped<T>(
    socket: &OwnedFd,
    until: Instant,
    kind: u16,
    fixed: usize,
    read: fn(&Message<'_>) -> Option<T>,
) -> io::Result<Vec<T>> {
    for _ in 0..DUMP_TRIES {
        ask(socket, kind, fixed)?;
        if let Some(all) = collected(|buf| netlink::receive(socket, buf), read, until)? {
            return Ok(all);
        }
    }
    Err(io::Error::other("what the kernel was asked kept changing as it was dumped"))
}

/// One dump's messages, as `receive` takes them in, each read by `read`:
/// what it gives, or `None` if the system changed it midway.
fn collected<T>(
    mut receive: impl FnMut(&mut [u8]) -> io::Result<Option<usize>>,
    read: fn(&Message<'_>) -> Option<T>,
    until: Instant,
) -> io::Result<Option<Vec<T>>> {
    let (mut all, mut buf, mut interrupted) = (Vec::new(), vec![0u8; 64 * 1024], false);
    loop {
        // Each receive waits at most `DUMP_WITHIN`, so this is never
        // passed by more.
        if Instant::now() >= until {
            let why = format!("the kernel didn't say what the machine's networks are within {READ_WITHIN:?}");
            return Err(io::Error::new(io::ErrorKind::TimedOut, why));
        }
        let Some(n) = receive(&mut buf)? else { continue };
        for message in netlink::messages(&buf[..n]) {
            interrupted |= message.flags & libc::NLM_F_DUMP_INTR as u16 != 0;
            match message.kind {
                DONE => return Ok((!interrupted).then_some(all)),
                ERROR => return Err(io::Error::other("the kernel refused a dump")),
                _ => all.extend(read(&message)),
            }
        }
    }
}

/// `nlmsghdr` types that end a dump.
const DONE: u16 = libc::NLMSG_DONE as u16;
const ERROR: u16 = libc::NLMSG_ERROR as u16;

/// Ask the kernel for a dump of `kind`, of every family.
fn ask(socket: &OwnedFd, kind: u16, fixed: usize) -> io::Result<()> {
    let len = netlink::HEADER + fixed;
    let mut request = vec![0u8; len];
    request[0..4].copy_from_slice(&(len as u32).to_ne_bytes());
    request[4..6].copy_from_slice(&kind.to_ne_bytes());
    request[6..8].copy_from_slice(&((libc::NLM_F_REQUEST | libc::NLM_F_DUMP) as u16).to_ne_bytes());
    request[8..12].copy_from_slice(&1u32.to_ne_bytes());
    let to = netlink::kernel();
    let size = std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t;
    // SAFETY: `request` is valid for its length and `to` for `size`, both
    // alive for the call.
    let sent = unsafe {
        libc::sendto(socket.as_raw_fd(), request.as_ptr().cast(), request.len(), 0, (&raw const to).cast(), size)
    };
    if sent < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// A link of the dump.
fn link(message: &Message<'_>) -> Option<Link> {
    let fixed = message.body.get(..LINK).filter(|_| message.kind == libc::RTM_NEWLINK)?;
    let index = u32::from_ne_bytes(fixed[4..8].try_into().unwrap());
    let mut link = Link { index, name: String::new(), carrier: 0, kind: LinkKind::Physical, master: None, lower: None };
    let mut in_another_namespace = false;
    for (attribute, data) in attributes(&message.body[LINK..]) {
        match attribute {
            libc::IFLA_IFNAME => link.name = text(data),
            libc::IFLA_CARRIER_CHANGES => link.carrier = u64::from(u32_of(data)?),
            libc::IFLA_MASTER => link.master = u32_of(data).filter(|master| *master != 0),
            libc::IFLA_LINK => link.lower = u32_of(data).filter(|lower| *lower != 0),
            libc::IFLA_LINK_NETNSID => in_another_namespace = true,
            libc::IFLA_LINKINFO => link.kind = kind(data),
            _ => {}
        }
    }
    if in_another_namespace {
        link.lower = None;
    }
    Some(link)
}

/// The kind a link's information (`IFLA_LINKINFO`) names.
fn kind(info: &[u8]) -> LinkKind {
    let named = attributes(info).find(|(attribute, _)| *attribute == libc::IFLA_INFO_KIND).map(|(_, data)| text(data));
    match named.as_deref() {
        None => LinkKind::Physical,
        Some("bond" | "team" | "vlan") => LinkKind::Stacking,
        Some(_) => LinkKind::Other,
    }
}

/// A string attribute, without its ending NUL.
fn text(data: &[u8]) -> String {
    String::from_utf8_lossy(data.split(|byte| *byte == 0).next().unwrap_or_default()).into_owned()
}

/// An address of the dump.
fn address(message: &Message<'_>) -> Option<Address> {
    let fixed = message.body.get(..ADDRESS).filter(|_| message.kind == libc::RTM_NEWADDR)?;
    let (family, index) = (fixed[0], u32::from_ne_bytes(fixed[4..8].try_into().unwrap()));
    // `ifa_prefixlen`: the subnet's length.
    let prefix = fixed[1];
    let mut flags = u32::from(fixed[2]);
    let (mut local, mut other) = (None, None);
    for (attribute, data) in attributes(&message.body[ADDRESS..]) {
        match attribute {
            // A point-to-point link's own address is its local one.
            libc::IFA_LOCAL => local = ip(family, data),
            libc::IFA_ADDRESS => other = ip(family, data),
            IFA_FLAGS => flags = u32_of(data)?,
            _ => {}
        }
    }
    let state = if flags & (libc::IFA_F_TENTATIVE | libc::IFA_F_DADFAILED) != 0 {
        AddressState::Tentative
    } else if flags & libc::IFA_F_DEPRECATED != 0 {
        AddressState::Deprecated
    } else {
        AddressState::Preferred
    };
    Some(Address { index, ip: local.or(other)?, prefix, state, port: None })
}

/// The default routes a route of the dump is, if it is one that carries
/// traffic: one for each usable next hop.
fn default_routes(message: &Message<'_>) -> Option<Vec<DefaultRoute>> {
    let fixed = message.body.get(..ROUTE).filter(|_| message.kind == libc::RTM_NEWROUTE)?;
    let (family, destination_len, table, kind) = (fixed[0], fixed[1], fixed[4], fixed[7]);
    let flags = u32::from_ne_bytes(fixed[8..12].try_into().unwrap());
    if destination_len != 0 || kind != libc::RTN_UNICAST {
        return None;
    }
    let route = Route::read(family, u32::from(table), flags, &message.body[ROUTE..])?;
    if route.table == u32::from(libc::RT_TABLE_LOCAL) {
        return None;
    }
    let usable =
        route.hops.into_iter().filter(|hop| hop.flags & (RTNH_F_DEAD | RTNH_F_LINKDOWN) == 0 && hop.index != 0);
    Some(usable.map(|hop| DefaultRoute { index: hop.index, gateway: hop.gateway, metric: route.metric }).collect())
}

/// What a route's attributes say: its table, its metric, and its next
/// hops (one, or a multipath route's each).
struct Route {
    table: u32,
    metric: u32,
    hops: Vec<Hop>,
}

impl Route {
    /// The route of `family` whose fixed part gave `table` and `flags`,
    /// and whose attributes are `attributes`.
    fn read(family: u8, table: u32, flags: u32, attributes: &[u8]) -> Option<Route> {
        let (mut route, mut hop, mut hops) =
            (Route { table, metric: 0, hops: Vec::new() }, Hop { flags, ..Hop::default() }, None);
        for (attribute, data) in netlink::attributes(attributes) {
            match attribute {
                libc::RTA_GATEWAY => hop.gateway = ip(family, data),
                libc::RTA_OIF => hop.index = u32_of(data)?,
                libc::RTA_TABLE => route.table = u32_of(data)?,
                libc::RTA_PRIORITY => route.metric = u32_of(data)?,
                libc::RTA_MULTIPATH => hops = Some(multipath(family, data)),
                _ => {}
            }
        }
        route.hops = hops.unwrap_or_else(|| vec![hop]);
        Some(route)
    }
}

/// One next hop of a route.
#[derive(Clone, Copy, Default)]
struct Hop {
    index: u32,
    gateway: Option<std::net::IpAddr>,
    flags: u32,
}

/// The next hops of a multipath route (`RTA_MULTIPATH`: `struct
/// rtnexthop`s, each with attributes of its own); one cut short ends
/// them.
fn multipath(family: u8, mut data: &[u8]) -> Vec<Hop> {
    /// `struct rtnexthop`: its length, flags, hops and interface.
    const NEXT_HOP: usize = 8;
    let mut hops = Vec::new();
    while let Some(fixed) = data.get(..NEXT_HOP) {
        let len = usize::from(u16::from_ne_bytes([fixed[0], fixed[1]]));
        let Some(whole) = data.get(..len).filter(|_| len >= NEXT_HOP) else { break };
        let (flags, index) = (u32::from(fixed[2]), u32::from_ne_bytes(fixed[4..8].try_into().unwrap()));
        let gateway = attributes(&whole[NEXT_HOP..]).find(|(kind, _)| *kind == libc::RTA_GATEWAY);
        hops.push(Hop { index, gateway: gateway.and_then(|(_, data)| ip(family, data)), flags });
        data = data.get(len.next_multiple_of(netlink::ALIGN)..).unwrap_or_default();
    }
    hops
}

/// A neighbour of the dump, if the kernel would send by it.
fn neighbour(message: &Message<'_>) -> Option<Neighbour> {
    let fixed = message.body.get(..NEIGHBOUR).filter(|_| message.kind == libc::RTM_NEWNEIGH)?;
    let (family, index) = (fixed[0], u32::from_ne_bytes(fixed[4..8].try_into().unwrap()));
    let state = u16::from_ne_bytes([fixed[8], fixed[9]]);
    let usable = libc::NUD_REACHABLE
        | libc::NUD_STALE
        | libc::NUD_DELAY
        | libc::NUD_PROBE
        | libc::NUD_PERMANENT
        | libc::NUD_NOARP;
    if state & usable == 0 {
        return None;
    }
    let (mut neighbour_ip, mut hardware) = (None, None);
    for (attribute, data) in attributes(&message.body[NEIGHBOUR..]) {
        match attribute {
            libc::NDA_DST => neighbour_ip = ip(family, data),
            libc::NDA_LLADDR => hardware = Hardware::of(data),
            _ => {}
        }
    }
    let confirmed = state & (libc::NUD_REACHABLE | libc::NUD_PERMANENT) != 0;
    Some(Neighbour { index, ip: neighbour_ip?, hardware: hardware?, confirmed })
}

#[cfg(test)]
mod tests;
