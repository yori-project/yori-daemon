//! Tests of hearing "nothing listens on that port", on Linux.

use super::NotListening;
use super::imp::*;
use std::net::{SocketAddr, UdpSocket};
use std::os::fd::AsRawFd;
use std::time::Duration;

fn addr(s: &str) -> SocketAddr {
    s.parse().unwrap()
}

/// Whether `socket` has the option on.
fn option(socket: &UdpSocket, level: libc::c_int, option: libc::c_int) -> bool {
    let mut on: libc::c_int = 0;
    let mut len = size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `on` and `len` outlive the call, and `len` is `on`'s size.
    let done = unsafe { libc::getsockopt(socket.as_raw_fd(), level, option, (&raw mut on).cast(), &raw mut len) };
    assert_eq!(done, 0);
    on != 0
}

/// A loopback port that refuses for as long as this is held.
fn refusing(at: &str) -> (UdpSocket, SocketAddr) {
    let socket = UdpSocket::bind(at).unwrap();
    let addr = socket.local_addr().unwrap();
    socket.connect(addr).unwrap();
    (socket, addr)
}

#[test]
fn only_port_unreachable_from_icmp_itself_counts() {
    let error = |origin, kind| Queued { origin, kind, sent_to: None };
    assert!(error(libc::SO_EE_ORIGIN_ICMP, (3, 3)).is_port_unreachable());
    assert!(error(libc::SO_EE_ORIGIN_ICMP6, (1, 4)).is_port_unreachable());
    // Network, host and protocol unreachable, a datagram too big,
    // filtered, time exceeded: none says the daemon is gone.
    for kind in [(3, 0), (3, 1), (3, 2), (3, 4), (3, 13), (11, 0), (1, 4)] {
        assert!(!error(libc::SO_EE_ORIGIN_ICMP, kind).is_port_unreachable(), "ICMP {kind:?}");
    }
    // No route, prohibited, address unreachable, too big, time exceeded.
    for kind in [(1, 0), (1, 1), (1, 3), (2, 0), (3, 0), (3, 3)] {
        assert!(!error(libc::SO_EE_ORIGIN_ICMP6, kind).is_port_unreachable(), "ICMPv6 {kind:?}");
    }
    // The same numbers from this machine itself, or from nobody.
    for origin in [libc::SO_EE_ORIGIN_NONE, libc::SO_EE_ORIGIN_LOCAL] {
        assert!(!error(origin, (3, 3)).is_port_unreachable());
        assert!(!error(origin, (1, 4)).is_port_unreachable());
    }
}

#[test]
fn an_error_is_for_the_address_dialed_only_when_address_and_port_are_the_same() {
    let to = addr("127.0.0.1:4710");
    assert!(same(Some(to), to));
    // IPv4 mapped into IPv6 is that IPv4 address, either way round.
    assert!(same(Some(addr("[::ffff:127.0.0.1]:4710")), to));
    assert!(same(Some(to), addr("[::ffff:127.0.0.1]:4710")));
    assert!(same(Some(addr("[::1]:4710")), addr("[::1]:4710")));
    assert!(!same(None, to));
    assert!(!same(Some(addr("127.0.0.1:4711")), to), "another port");
    assert!(!same(Some(addr("127.0.0.2:4710")), to), "another address");
    assert!(!same(Some(addr("[::1]:4710")), to), "another family");
    assert!(!same(Some(addr("[::ffff:127.0.0.2]:4710")), to));
}

#[test]
fn an_address_is_read_as_the_kernel_wrote_it() {
    for text in ["127.0.0.1:4710", "10.1.2.3:1", "[::1]:4710", "[fe80::1234]:65535", "[::ffff:10.0.0.9]:80"] {
        let want = addr(text);
        let from = socket2::SockAddr::from(want);
        // SAFETY: all zeroes is a valid sockaddr_storage, and what
        // socket2 holds is at most one long.
        let mut name: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        unsafe {
            std::ptr::copy_nonoverlapping(from.as_ptr().cast::<u8>(), (&raw mut name).cast::<u8>(), from.len() as usize)
        };
        assert_eq!(address(&name, from.len() as usize), Some(want), "{text}");
        // Cut short, or of no family we know: no address.
        assert_eq!(address(&name, from.len() as usize - 1), None, "{text}");
    }
    // SAFETY: as above.
    let unknown: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
    assert_eq!(address(&unknown, size_of::<libc::sockaddr_storage>()), None);
}

/// The OS is asked to report errors only while someone reads them:
/// left on with no reader, they would wait unread against the
/// socket's receive buffer.
#[tokio::test]
async fn the_socket_reports_errors_only_while_it_is_watched() {
    for (at, level, option) in
        [("127.0.0.1:0", libc::IPPROTO_IP, libc::IP_RECVERR), ("[::1]:0", libc::IPPROTO_IPV6, libc::IPV6_RECVERR)]
    {
        let socket = UdpSocket::bind(at).unwrap();
        assert!(!self::option(&socket, level, option));
        let watch = NotListening::watch(&socket, socket.local_addr().unwrap());
        assert!(self::option(&socket, level, option), "{at}");
        drop(watch);
        assert!(!self::option(&socket, level, option), "{at}: still on with nobody reading");
    }
}

/// "Port unreachable" for another address than the one watched, on
/// the same socket, is read and dropped; for the one watched, said.
#[tokio::test]
async fn port_unreachable_for_another_address_says_nothing() {
    for local in ["127.0.0.1:0", "[::1]:0"] {
        let (_held, to) = refusing(local);
        let (_other_held, other) = refusing(local);
        let socket = UdpSocket::bind(local).unwrap();
        let watch = NotListening::watch(&socket, to);
        socket.send_to(b"anyone?", other).unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(300), watch.said()).await.is_err(), "{local}");
        socket.send_to(b"anyone?", to).unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(10), watch.said()).await.is_ok(), "{local}");
    }
}
