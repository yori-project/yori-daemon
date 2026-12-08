use super::*;
use crate::platform::netlink::message;
use std::net::IpAddr;

/// The one message in `bytes`, read by `read`.
fn read_one<T>(bytes: &[u8], read: fn(&Message<'_>) -> Option<T>) -> Option<T> {
    netlink::messages(bytes).next().and_then(|message| read(&message))
}

fn link_fixed(index: u32) -> Vec<u8> {
    let mut fixed = vec![0; LINK];
    fixed[4..8].copy_from_slice(&index.to_ne_bytes());
    fixed
}

/// A nested attribute's bytes: `attributes`, each with its header.
fn nested(attributes: &[(u16, &[u8])]) -> Vec<u8> {
    let bytes = message(0, &[], attributes);
    bytes[netlink::HEADER..].to_vec()
}

#[test]
fn a_link_s_carrier_changes_kind_master_and_lower_are_read_and_a_lower_in_another_namespace_is_not() {
    let name = b"vlan7\0";
    let info = nested(&[(libc::IFLA_INFO_KIND, b"vlan\0")]);
    let attributes: &[(u16, &[u8])] = &[
        (libc::IFLA_IFNAME, name),
        (libc::IFLA_CARRIER_CHANGES, &5u32.to_ne_bytes()),
        (libc::IFLA_MASTER, &10u32.to_ne_bytes()),
        (libc::IFLA_LINK, &2u32.to_ne_bytes()),
        (libc::IFLA_LINKINFO, &info),
    ];
    let read = read_one(&message(libc::RTM_NEWLINK, &link_fixed(7), attributes), link).unwrap();
    assert_eq!(
        read,
        Link { index: 7, name: "vlan7".into(), carrier: 5, kind: LinkKind::Stacking, master: Some(10), lower: Some(2) }
    );
    let veth = nested(&[(libc::IFLA_INFO_KIND, b"veth\0")]);
    let elsewhere: &[(u16, &[u8])] = &[
        (libc::IFLA_LINK, &3u32.to_ne_bytes()),
        (libc::IFLA_LINK_NETNSID, &0i32.to_ne_bytes()),
        (libc::IFLA_LINKINFO, &veth),
    ];
    let read = read_one(&message(libc::RTM_NEWLINK, &link_fixed(8), elsewhere), link).unwrap();
    assert_eq!((read.kind, read.lower), (LinkKind::Other, None));
    let physical = read_one(&message(libc::RTM_NEWLINK, &link_fixed(2), &[]), link).unwrap();
    assert_eq!(physical.kind, LinkKind::Physical);
}

#[test]
fn an_address_s_state_comes_from_its_flags_its_local_address_first_with_its_subnet_s_length() {
    let fixed = |flags: u8| [libc::AF_INET6 as u8, 64, flags, 0, 3, 0, 0, 0];
    let ip6 = [0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 7];
    let at = |flags: u8, more: &[(u16, &[u8])]| {
        let mut attributes: Vec<(u16, &[u8])> = vec![(libc::IFA_ADDRESS, &ip6)];
        attributes.extend_from_slice(more);
        read_one(&message(libc::RTM_NEWADDR, &fixed(flags), &attributes), address).unwrap().state
    };
    assert_eq!(at(0, &[]), AddressState::Preferred);
    assert_eq!(at(libc::IFA_F_TENTATIVE as u8, &[]), AddressState::Tentative);
    assert_eq!(at(0, &[(IFA_FLAGS, &libc::IFA_F_DEPRECATED.to_ne_bytes())]), AddressState::Deprecated);
    assert_eq!(at(0, &[(IFA_FLAGS, &libc::IFA_F_DADFAILED.to_ne_bytes())]), AddressState::Tentative);
    let (local, peer) = ([192, 0, 2, 7], [192, 0, 2, 9]);
    let v4 = [libc::AF_INET as u8, 32, 0, 0, 3, 0, 0, 0];
    let attributes: &[(u16, &[u8])] = &[(libc::IFA_ADDRESS, &peer), (libc::IFA_LOCAL, &local)];
    let read = read_one(&message(libc::RTM_NEWADDR, &v4, attributes), address).unwrap();
    assert_eq!((read.index, read.ip, read.prefix), (3, IpAddr::from(local), 32));
    let on_a_lan = [libc::AF_INET as u8, 24, 0, 0, 3, 0, 0, 0];
    let read = read_one(&message(libc::RTM_NEWADDR, &on_a_lan, &[(libc::IFA_LOCAL, &local)]), address).unwrap();
    assert_eq!(read.prefix, 24);
}

fn route_fixed(family: i32, destination_len: u8, table: u8, flags: u32) -> Vec<u8> {
    let mut fixed = vec![0; ROUTE];
    (fixed[0], fixed[1], fixed[4], fixed[7]) = (family as u8, destination_len, table, libc::RTN_UNICAST);
    fixed[8..12].copy_from_slice(&flags.to_ne_bytes());
    fixed
}

fn routes(bytes: &[u8]) -> Vec<DefaultRoute> {
    netlink::messages(bytes).filter_map(|message| default_routes(&message)).flatten().collect()
}

#[test]
fn default_routes_of_every_table_but_the_local_one_are_read_and_others_and_unusable_ones_passed_over() {
    let gateway = [192, 0, 2, 1];
    let main: &[(u16, &[u8])] = &[
        (libc::RTA_GATEWAY, &gateway),
        (libc::RTA_OIF, &3u32.to_ne_bytes()),
        (libc::RTA_PRIORITY, &600u32.to_ne_bytes()),
    ];
    let mut bytes = message(libc::RTM_NEWROUTE, &route_fixed(libc::AF_INET, 0, libc::RT_TABLE_MAIN, 0), main);
    // A tunnel's, in a table of its own, with no gateway.
    let tunnel: &[(u16, &[u8])] = &[(libc::RTA_TABLE, &51820u32.to_ne_bytes()), (libc::RTA_OIF, &9u32.to_ne_bytes())];
    bytes.extend(message(libc::RTM_NEWROUTE, &route_fixed(libc::AF_INET6, 0, 0, 0), tunnel));
    bytes.extend(message(libc::RTM_NEWROUTE, &route_fixed(libc::AF_INET, 24, libc::RT_TABLE_MAIN, 0), main));
    bytes.extend(message(libc::RTM_NEWROUTE, &route_fixed(libc::AF_INET, 0, libc::RT_TABLE_LOCAL, 0), main));
    let down = route_fixed(libc::AF_INET, 0, libc::RT_TABLE_MAIN, RTNH_F_LINKDOWN);
    bytes.extend(message(libc::RTM_NEWROUTE, &down, main));
    assert_eq!(
        routes(&bytes),
        [
            DefaultRoute { index: 3, gateway: Some(IpAddr::from(gateway)), metric: 600 },
            DefaultRoute { index: 9, gateway: None, metric: 0 },
        ]
    );
    assert!(routes(&bytes[..20]).is_empty(), "cut short");
}

/// One `struct rtnexthop` with a gateway.
fn next_hop(flags: u8, index: u32, gateway: [u8; 4]) -> Vec<u8> {
    let attribute = nested(&[(libc::RTA_GATEWAY, &gateway)]);
    let mut hop = vec![0u8; 8];
    hop[0..2].copy_from_slice(&((8 + attribute.len()) as u16).to_ne_bytes());
    hop[2] = flags;
    hop[4..8].copy_from_slice(&index.to_ne_bytes());
    hop.extend(attribute);
    hop
}

#[test]
fn a_multipath_default_route_is_each_of_its_usable_next_hops() {
    let hops = [
        next_hop(0, 3, [192, 0, 2, 1]),
        next_hop(RTNH_F_DEAD as u8, 4, [198, 51, 100, 1]),
        next_hop(RTNH_F_LINKDOWN as u8, 5, [203, 0, 113, 1]),
        next_hop(0, 6, [192, 0, 2, 2]),
    ]
    .concat();
    let attributes: &[(u16, &[u8])] = &[(libc::RTA_MULTIPATH, &hops), (libc::RTA_PRIORITY, &100u32.to_ne_bytes())];
    let bytes = message(libc::RTM_NEWROUTE, &route_fixed(libc::AF_INET, 0, libc::RT_TABLE_MAIN, 0), attributes);
    assert_eq!(
        routes(&bytes),
        [
            DefaultRoute { index: 3, gateway: Some(IpAddr::from([192, 0, 2, 1])), metric: 100 },
            DefaultRoute { index: 6, gateway: Some(IpAddr::from([192, 0, 2, 2])), metric: 100 },
        ]
    );
    // A next hop cut short ends them.
    let short = &hops[..hops.len() - 3];
    let attributes: &[(u16, &[u8])] = &[(libc::RTA_MULTIPATH, short)];
    let bytes = message(libc::RTM_NEWROUTE, &route_fixed(libc::AF_INET, 0, libc::RT_TABLE_MAIN, 0), attributes);
    assert_eq!(routes(&bytes).len(), 1);
}

fn neighbour_fixed(index: u32, state: u16) -> Vec<u8> {
    let mut fixed = vec![0; NEIGHBOUR];
    fixed[0] = libc::AF_INET as u8;
    fixed[4..8].copy_from_slice(&index.to_ne_bytes());
    fixed[8..10].copy_from_slice(&state.to_ne_bytes());
    fixed
}

#[test]
fn a_neighbour_is_read_when_the_kernel_sends_by_it_confirmed_only_when_reachable_or_permanent() {
    let (router, hardware) = ([192, 0, 2, 1], [2, 0, 0, 0, 0, 0xa]);
    let attributes: &[(u16, &[u8])] = &[(libc::NDA_DST, &router), (libc::NDA_LLADDR, &hardware)];
    let read = |state| read_one(&message(libc::RTM_NEWNEIGH, &neighbour_fixed(3, state), attributes), neighbour);
    let reachable = read(libc::NUD_REACHABLE).unwrap();
    assert_eq!((reachable.index, reachable.ip, reachable.confirmed), (3, IpAddr::from(router), true));
    assert_eq!(reachable.hardware, Hardware::of(&hardware).unwrap());
    assert!(read(libc::NUD_PERMANENT).unwrap().confirmed);
    for kept in [libc::NUD_STALE, libc::NUD_DELAY, libc::NUD_PROBE] {
        assert!(!read(kept).unwrap().confirmed, "{kept}");
    }
    assert_eq!(read(libc::NUD_INCOMPLETE), None);
    assert_eq!(read(libc::NUD_FAILED), None);
}

#[test]
fn the_machine_s_networks_can_be_read_without_privileges() {
    let reading = read().expect("no reading");
    let loopback = reading.links.iter().find(|link| link.name == "lo").expect("no loopback");
    let held = reading.addresses.iter().filter(|address| address.index == loopback.index);
    assert!(held.map(|address| address.ip).any(|ip| ip.is_loopback()));
}

#[test]
fn a_look_reads_without_the_neighbours_but_never_without_the_links_addresses_or_routes() {
    fn failed<T>() -> io::Result<Vec<T>> {
        Err(io::Error::other("the kernel refused a dump"))
    }
    let all = || Dumps {
        links: Ok(Vec::new()),
        addresses: Ok(Vec::new()),
        defaults: Ok(Vec::new()),
        neighbours: Ok(Vec::new()),
    };
    let read = reading(Dumps { neighbours: failed(), ..all() }).expect("the neighbours failing failed the look");
    assert!(read.neighbours.is_empty(), "no router's hardware address is known");
    assert!(reading(Dumps { links: failed(), ..all() }).is_err());
    assert!(reading(Dumps { addresses: failed(), ..all() }).is_err());
    assert!(reading(Dumps { defaults: failed(), ..all() }).is_err());
}

#[test]
fn a_dump_that_never_ends_is_given_up_by_its_deadline() {
    // #240: each receive had its own timeout, but nothing bounded a dump
    // as a whole, so one that never said it was done held its look for
    // ever.
    let (told, done) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let never_done = |buf: &mut [u8]| {
            let bytes = message(libc::RTM_NEWLINK, &link_fixed(7), &[]);
            buf[..bytes.len()].copy_from_slice(&bytes);
            Ok(Some(bytes.len()))
        };
        let until = Instant::now() + Duration::from_millis(100);
        let _ = told.send(collected(never_done, link, until).map(|_| ()));
    });
    let given_up = done.recv_timeout(Duration::from_secs(5)).expect("the dump was never given up");
    assert_eq!(given_up.map_err(|e| e.kind()), Err(io::ErrorKind::TimedOut));
}
