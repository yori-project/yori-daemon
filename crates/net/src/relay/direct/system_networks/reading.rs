//! What one look reads of this machine's networks, in one go: every interface
//! in the system's link dump, every address with its state, every default route
//! that carries traffic, and the neighbour entries of the routers. The
//! operating system's adapter fills it (`crate::platform::network_state`); a
//! test's listed addresses read as one interface ([`Reading::listed`]). What it
//! comes to is decided elsewhere ([`super::epochs`]), the same on every
//! system.

use std::net::{IpAddr, SocketAddr};

/// The index the interface a test's listed addresses are on goes by.
pub(crate) const LISTED_INDEX: u32 = 1;

/// The index the loopback beside a test's listed addresses goes by.
const LISTED_LOOPBACK: u32 = 2;

/// The most bytes of a hardware address kept: more than any link has.
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
const HARDWARE_MOST: usize = 32;

/// What one look read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Reading {
    pub links: Vec<Link>,
    pub addresses: Vec<Address>,
    /// The default routes that carry traffic: those the system marks
    /// unusable are left out.
    pub defaults: Vec<DefaultRoute>,
    /// The neighbour entries the system holds in a state it would send
    /// by.
    pub neighbours: Vec<Neighbour>,
}

/// One interface of the link dump.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Link {
    pub index: u32,
    pub name: String,
    /// What says its carrier changed: Linux's count of carrier changes,
    /// macOS's time of the last change; any other value is another
    /// carrier.
    pub carrier: u64,
    pub kind: LinkKind,
    /// The bridge or bond it is a port of.
    pub master: Option<u32>,
    /// The link it is stacked on, in this namespace (a VLAN's).
    pub lower: Option<u32>,
}

/// What kind of device a link is, as far as its carrier counts for an
/// interface above it.
// Only Linux's link dump says a link's kind and what it is stacked on:
// elsewhere every link reads as a device of its own.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkKind {
    /// A device of its own (no kind is named for it).
    Physical,
    /// A bond, a team or a VLAN: stacked on devices that may be physical.
    Stacking,
    /// Anything else: a bridge, a veth, a tunnel, a tap.
    Other,
}

/// One address of an interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Address {
    pub index: u32,
    pub ip: IpAddr,
    /// How many leading bits of `ip` name its subnet (what
    /// is on a LAN); all of them for a test's listed address.
    pub prefix: u8,
    pub state: AddressState,
    /// The port a test's listed address is told at; `None` for the
    /// system's, told at the socket's own port.
    pub port: Option<u16>,
}

/// What an address may be used for now.
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum AddressState {
    /// For anything.
    Preferred,
    /// For the flows that use it already, not new ones.
    Deprecated,
    /// Not yet (duplicate address detection under way, or failed).
    Tentative,
}

/// A default route that carries traffic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DefaultRoute {
    /// The interface it leaves by.
    pub index: u32,
    /// Its next hop; `None` on a link with no gateway (a tunnel's).
    pub gateway: Option<IpAddr>,
    pub metric: u32,
}

/// A neighbour entry: an address on a link, and its hardware address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Neighbour {
    pub index: u32,
    pub ip: IpAddr,
    pub hardware: Hardware,
    /// The system holds it as confirmed now (Linux `NUD_REACHABLE` or
    /// `NUD_PERMANENT`), not only kept from before.
    pub confirmed: bool,
}

/// A hardware address, as the system gives it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Hardware(Vec<u8>);

impl Hardware {
    /// `bytes` as a hardware address: `None` when empty or longer than
    /// any link's.
    #[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
    pub(crate) fn of(bytes: &[u8]) -> Option<Hardware> {
        (!bytes.is_empty() && bytes.len() <= HARDWARE_MOST).then(|| Hardware(bytes.to_vec()))
    }
}

impl Reading {
    /// A test's listed addresses, on a network numbered `network`, as one
    /// interface ([`crate::relay::TEST_ADDRESSES_VAR`]): its carrier is the
    /// network's number, so another number is another network; its
    /// addresses are preferred and told at the ports listed; and it
    /// carries a default route, with no gateway, as a machine with only
    /// these addresses would. Beside it, the loopback every machine has,
    /// with what of `127.0.0.1` and `::1` isn't listed, carrying no
    /// default route.
    pub(crate) fn listed(addresses: &[SocketAddr], network: u64) -> Reading {
        let link = |index: u32, name: &str, carrier: u64| Link {
            index,
            name: name.into(),
            carrier,
            kind: LinkKind::Physical,
            master: None,
            lower: None,
        };
        let address = |listed: &SocketAddr| Address {
            index: LISTED_INDEX,
            ip: listed.ip().to_canonical(),
            prefix: super::lan::whole(listed.ip().to_canonical()),
            state: AddressState::Preferred,
            port: Some(listed.port()),
        };
        let listed: Vec<Address> = addresses.iter().map(address).collect();
        let loopback = [IpAddr::from([127, 0, 0, 1]), IpAddr::from(std::net::Ipv6Addr::LOCALHOST)];
        let loopback: Vec<Address> = loopback
            .into_iter()
            .filter(|ip| listed.iter().all(|listed| listed.ip != *ip))
            .map(|ip| Address {
                index: LISTED_LOOPBACK,
                ip,
                prefix: super::lan::whole(ip),
                state: AddressState::Preferred,
                port: None,
            })
            .collect();
        let default = DefaultRoute { index: LISTED_INDEX, gateway: None, metric: 0 };
        Reading {
            links: vec![link(LISTED_INDEX, "listed", network), link(LISTED_LOOPBACK, "loopback", 0)],
            addresses: listed.into_iter().chain(loopback).collect(),
            defaults: vec![default],
            neighbours: Vec::new(),
        }
    }
}
