use super::*;

/// An `inet_diag_msg` as the kernel writes it, in a netlink message.
fn message(family: u8, state: u8, port: u16, address: [u8; 16], uid: u32, inode: u32) -> Vec<u8> {
    let mut body = vec![family, state, 0, 0];
    body.extend_from_slice(&port.to_be_bytes());
    body.extend_from_slice(&[0, 0]);
    body.extend_from_slice(&address);
    body.extend_from_slice(&[0; 16]);
    body.extend_from_slice(&[0; 4]);
    body.extend_from_slice(&[0; 8]);
    body.resize(64, 0);
    body.extend_from_slice(&uid.to_ne_bytes());
    body.extend_from_slice(&inode.to_ne_bytes());
    framed(20, &body)
}

fn framed(kind: u16, body: &[u8]) -> Vec<u8> {
    let len = u32::try_from(HEADER + body.len()).unwrap();
    let mut bytes = len.to_ne_bytes().to_vec();
    bytes.extend_from_slice(&kind.to_ne_bytes());
    bytes.extend_from_slice(&[0; 10]);
    bytes.extend_from_slice(body);
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    bytes
}

fn v4(a: [u8; 4]) -> [u8; 16] {
    let mut bytes = [0; 16];
    bytes[..4].copy_from_slice(&a);
    bytes
}

#[test]
fn a_request_asks_for_one_familys_listening_tcp_sockets() {
    let r = request(AF_INET6, 7);
    assert_eq!(r.len(), 72);
    assert_eq!(u32_at(&r, 0), 72);
    assert_eq!(u16::from_ne_bytes([r[4], r[5]]), SOCK_DIAG_BY_FAMILY);
    assert_eq!(u16::from_ne_bytes([r[6], r[7]]), 0x301, "a dump");
    assert_eq!(u32_at(&r, 8), 7);
    assert_eq!(&r[16..20], &[AF_INET6, IPPROTO_TCP, 0, 0]);
    assert_eq!(u32_at(&r, 20), 1 << 10, "listening only");
    assert!(r[24..].iter().all(|&b| b == 0), "no socket named");
}

#[test]
fn an_answer_lists_each_listening_socket_with_its_owner_and_inode() {
    let mut datagram = message(AF_INET, 10, 5173, v4([127, 0, 0, 1]), 1000, 42);
    let mut v6 = [0u8; 16];
    v6[15] = 1;
    datagram.extend(message(AF_INET6, 10, 8080, v6, 0, 43));
    let a = answer(&datagram).unwrap();
    assert!(!a.done);
    assert_eq!(
        a.sockets,
        [
            Listening { inode: 42, uid: 1000, port: Port { port: 5173, address: "127.0.0.1".parse().unwrap() } },
            Listening { inode: 43, uid: 0, port: Port { port: 8080, address: "::1".parse().unwrap() } },
        ]
    );
}

#[test]
fn the_dump_ends_with_done() {
    let mut datagram = message(AF_INET, 10, 3000, v4([0; 4]), 1, 2);
    datagram.extend(framed(NLMSG_DONE, &[0; 4]));
    let a = answer(&datagram).unwrap();
    assert!(a.done);
    assert_eq!(a.sockets.len(), 1);
}

#[test]
fn a_socket_not_listening_or_on_no_port_or_of_another_family_is_left_out() {
    let mut datagram = message(AF_INET, 1, 3000, v4([0; 4]), 1, 2);
    datagram.extend(message(AF_INET, 10, 0, v4([0; 4]), 1, 3));
    datagram.extend(message(1, 10, 3000, v4([0; 4]), 1, 4));
    assert_eq!(answer(&datagram).unwrap().sockets, []);
}

#[test]
fn an_error_the_kernel_answers_with_is_an_error() {
    let errno = -libc::EPERM;
    let e = answer(&framed(NLMSG_ERROR, &errno.to_ne_bytes())).unwrap_err();
    assert_eq!(e.raw_os_error(), Some(libc::EPERM));
}

#[test]
fn a_message_cut_short_is_an_error_not_part_of_a_listing() {
    let datagram = message(AF_INET, 10, 3000, v4([0; 4]), 1, 2);
    assert!(answer(&datagram[..datagram.len() - 8]).is_err(), "its length past the datagram");
    let short = framed(20, &[AF_INET, 10, 0, 0]);
    assert!(answer(&short).is_err(), "a body too short for a socket");
}
