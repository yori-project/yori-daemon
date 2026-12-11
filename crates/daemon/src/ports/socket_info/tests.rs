use super::*;

/// A `socket_fdinfo` as the kernel fills it, for a TCP socket.
fn info(family: i32, state: i32, port: u16, version: u8, address: [u8; 16]) -> [u8; SIZE] {
    let mut info = [0u8; SIZE];
    info[FAMILY..FAMILY + 4].copy_from_slice(&family.to_le_bytes());
    info[KIND..KIND + 4].copy_from_slice(&SOCKINFO_TCP.to_le_bytes());
    // An int holding the port in network order.
    let port = i32::from(u16::from_ne_bytes(port.to_be_bytes()));
    info[LOCAL_PORT..LOCAL_PORT + 4].copy_from_slice(&port.to_le_bytes());
    info[VERSION] = version;
    info[LOCAL_ADDRESS..LOCAL_ADDRESS + 16].copy_from_slice(&address);
    info[TCP_STATE..TCP_STATE + 4].copy_from_slice(&state.to_le_bytes());
    info
}

fn v4(a: [u8; 4]) -> [u8; 16] {
    let mut bytes = [0; 16];
    bytes[12..].copy_from_slice(&a);
    bytes
}

#[test]
fn a_listening_ipv4_socket_says_its_port_and_address() {
    let port = listening(&info(AF_INET, LISTENING, 5173, 0x1, v4([127, 0, 0, 1])));
    assert_eq!(port, Some(Port { port: 5173, address: "127.0.0.1".parse().unwrap() }));
}

#[test]
fn a_listening_ipv6_socket_says_its_address_whatever_ipv4_it_takes_too() {
    let port = listening(&info(AF_INET6, LISTENING, 8080, 0x1 | 0x2, [0; 16]));
    assert_eq!(port, Some(Port { port: 8080, address: "::".parse().unwrap() }));
}

#[test]
fn a_socket_not_listening_or_not_tcp_is_none() {
    assert_eq!(listening(&info(AF_INET, 4, 5173, 0x1, v4([0; 4]))), None, "established");
    let mut udp = info(AF_INET, LISTENING, 5173, 0x1, v4([0; 4]));
    udp[KIND..KIND + 4].copy_from_slice(&1i32.to_le_bytes());
    assert_eq!(listening(&udp), None);
    assert_eq!(listening(&info(1, LISTENING, 5173, 0, [0; 16])), None, "a Unix socket");
}
