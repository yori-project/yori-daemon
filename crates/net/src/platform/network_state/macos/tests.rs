use super::*;

/// A message of `kind`, `header` bytes long with `fields` written at
/// their offsets, then `addresses`.
fn message(kind: u8, header: usize, fields: &[(usize, &[u8])], addresses: &[&[u8]]) -> Vec<u8> {
    let mut bytes = vec![0; header];
    bytes[3] = kind;
    for (at, field) in fields {
        bytes[*at..*at + field.len()].copy_from_slice(field);
    }
    for address in addresses {
        bytes.extend_from_slice(address);
        bytes.resize(bytes.len().next_multiple_of(4), 0);
    }
    let len = bytes.len() as u16;
    bytes[0..2].copy_from_slice(&len.to_ne_bytes());
    bytes
}

fn v4(ip: [u8; 4]) -> Vec<u8> {
    let mut address = vec![16, INET, 0, 0];
    address.extend_from_slice(&ip);
    address.resize(16, 0);
    address
}

/// A link-layer address of interface `index`, named `name`, holding
/// `hardware`.
fn link(index: u16, name: &[u8], hardware: &[u8]) -> Vec<u8> {
    let mut address = vec![0, LINK, 0, 0, 6, name.len() as u8, hardware.len() as u8, 0];
    address[2..4].copy_from_slice(&index.to_ne_bytes());
    address.extend_from_slice(name);
    address.extend_from_slice(hardware);
    address[0] = address.len() as u8;
    address
}

fn bits(numbers: &[usize]) -> [u8; 4] {
    numbers.iter().fold(0i32, |bits, number| bits | 1 << number).to_ne_bytes()
}

/// A route out of interface 5 to `destination` through `gateway`, with
/// `flags`, its mask cut short to nothing when it is a default route.
fn route(destination: [u8; 4], gateway: &[u8], flags: i32, expire: i32) -> Vec<u8> {
    let route_bits = bits(&[DESTINATION, GATEWAY, NETMASK]);
    let (index, flags, expire) = (5u16.to_ne_bytes(), flags.to_ne_bytes(), expire.to_ne_bytes());
    let fields: &[(usize, &[u8])] =
        &[(ROUTE_INDEX, &index), (ROUTE_FLAGS, &flags), (ROUTE_BITS, &route_bits), (ROUTE_EXPIRE, &expire)];
    let mask: &[u8] = if destination == [0; 4] { &[0, 0, 0, 0] } else { &[8, INET, 0, 0, 255, 255, 255, 0] };
    message(GET, ROUTE_HEADER, fields, &[&v4(destination), gateway, mask])
}

#[test]
fn a_dump_gives_its_default_routes_an_interface_s_own_scoped_one_ranked_after_the_others() {
    let gateway = v4([192, 0, 2, 1]);
    let dump = [
        route([0; 4], &gateway, UP, 0),
        route([0; 4], &gateway, UP | INTERFACE_SCOPE, 0),
        route([192, 0, 2, 0], &gateway, UP, 0),
        route([0; 4], &gateway, 0, 0),
    ]
    .concat();
    let gateway = Some(IpAddr::from([192, 0, 2, 1]));
    assert_eq!(
        defaults(&dump),
        [DefaultRoute { index: 5, gateway, metric: 0 }, DefaultRoute { index: 5, gateway, metric: 1 }]
    );
    assert_eq!(defaults(&dump[..dump.len() - 1]).len(), 2, "one cut short is passed over");
}

#[test]
fn a_link_layer_entry_gives_its_router_s_hardware_address_confirmed_when_permanent_or_just_refreshed() {
    let (now, max_age) = (1_000_000, 1200);
    let hardware = [2, 0, 0, 0, 0, 0xa];
    let entry = |expire| route([192, 0, 2, 1], &link(5, b"en0", &hardware), UP, expire);
    let read = |expire| neighbours(&entry(expire), now, max_age);
    let fresh = read((now + max_age - 2) as i32);
    assert_eq!(fresh.len(), 1);
    assert_eq!((fresh[0].index, fresh[0].ip), (5, IpAddr::from([192, 0, 2, 1])));
    assert_eq!((fresh[0].hardware.clone(), fresh[0].confirmed), (Hardware::of(&hardware).unwrap(), true));
    assert!(read(0)[0].confirmed, "permanent");
    assert!(!read((now + max_age - 60) as i32)[0].confirmed, "refreshed a minute ago");
    let incomplete = route([192, 0, 2, 1], &link(5, b"en0", &[]), UP, 0);
    assert!(neighbours(&incomplete, now, max_age).is_empty(), "no hardware address yet");
}

#[test]
fn a_netmask_s_length_is_its_leading_ones_however_short_the_system_cut_it() {
    let v4 = |mask: &[u8]| [&[16, INET, 0, 0][..], mask].concat();
    assert_eq!(prefix_of(&v4(&[255, 255, 255, 0]), false), 24);
    assert_eq!(prefix_of(&v4(&[255, 255, 240]), false), 20, "cut after its last byte that isn't zero");
    assert_eq!(prefix_of(&v4(&[255, 255, 255, 255]), false), 32);
    assert_eq!(prefix_of(&[], false), 0);
    let v6 = [&[28, INET6, 0, 0, 0, 0, 0, 0][..], &[0xff; 8]].concat();
    assert_eq!(prefix_of(&v6, true), 64);
}
