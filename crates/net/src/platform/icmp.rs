//! A dialing socket hears its machine say "nothing listens on that port".
//!
//! A machine that is up, with no daemon bound to the port dialed, answers
//! each datagram with ICMP "port unreachable" (type 3 code 3; for IPv6,
//! type 1 code 4). That is a fact, sent at once, where the transport
//! otherwise learns it only by waiting out a timer: a handshake's
//! patience, or a connection's idle timeout. A network that is cut sends
//! nothing back, so those timers stay for it.
//!
//! - **Linux** passes the error to a socket that asks (`IP_RECVERR`,
//!   `IPV6_RECVERR`): each one waits on the socket's error queue, apart
//!   from its datagrams, until it is read. [`NotListening`] asks, for as
//!   long as it lives, and reads the queue through a descriptor of its
//!   own for the same socket; every other error queued (a host or network
//!   unreachable, a datagram too big, "port unreachable" for another
//!   address) is read and dropped, since none of them says the daemon
//!   dialed is gone.
//!
//!   Asking changes what the socket's owner sees too: each error also
//!   becomes the socket's pending error, which its next plain read or
//!   write returns once (`ECONNREFUSED`, `EHOSTUNREACH`, …), ahead of a
//!   datagram that waits. The transport must take that for what it is and
//!   read again. quinn 0.11 does: its tokio socket reads again after any
//!   error, and quinn-udp's send logs an error and goes on; but quinn's
//!   endpoint ends on a read error it is handed, so
//!   `a_connection_goes_on_while_errors_for_another_address_arrive`
//!   (`tests/quic.rs`) holds a quinn upgrade to it.
//! - **Elsewhere** (macOS, the BSDs) the OS tells only a *connected* UDP
//!   socket, as an error from its next read or write, and has no error
//!   queue; the transport's sockets aren't connected (it names the
//!   destination of every datagram, which those systems refuse on a
//!   connected socket), so nothing is heard and [`NotListening::said`]
//!   never resolves: the timers decide, as before.
//!
//! **The error isn't authenticated, and forging it takes no place on the
//! path.** The kernel hands a socket any ICMP error that quotes a
//! datagram from the socket's own address and port, and what is acted on
//! here must also quote the address and port dialed. The address dialed
//! and the dialer's own address are known or guessable, so anyone who
//! can send the dialer a packet, from anywhere, has only its source port
//! to find: at most 65,536 forged packets. So what is heard here is a
//! hint and never ends a connection whose peer TLS proved: a connection only
//! passes it on ([`crate::quic::Path::said_not_listening`]), and whoever holds
//! it dials afresh to find out. A dial in progress, which has proved
//! nothing yet, fails on it and is tried again. QUIC's own packets can't
//! be forged that way.

use std::net::{SocketAddr, UdpSocket};

/// Hears, for one socket that sends to one address, the machine there say
/// that nothing listens on that port. The transport's dialer has one for
/// each socket it dials from; the scenario harness's network has one for
/// each socket it passes datagrams on from, to pass the same on.
pub struct NotListening(imp::Watch);

impl NotListening {
    /// Ask the OS to report it for `socket`, which sends to `to`. Call it
    /// before anything is sent, inside a tokio runtime. Where the OS can't
    /// report it, or refuses to, nothing is ever heard.
    pub fn watch(socket: &UdpSocket, to: SocketAddr) -> NotListening {
        NotListening(imp::Watch::new(socket, to))
    }

    /// Resolves each time the machine at `to` has said nothing listens on
    /// that port; never, if it doesn't. Cancel-safe: an error is read and
    /// answered without waiting in between.
    pub async fn said(&self) {
        self.0.said().await
    }
}

impl std::fmt::Debug for NotListening {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NotListening")
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::io;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
    use std::os::fd::{AsRawFd, OwnedFd, RawFd};
    use tokio::io::unix::AsyncFd;
    use tokio::io::{Interest, Ready};

    /// ICMP's "destination unreachable", "port unreachable".
    const ICMP_PORT_UNREACHABLE: (u8, u8) = (3, 3);
    /// ICMPv6's.
    const ICMP6_PORT_UNREACHABLE: (u8, u8) = (1, 4);

    /// The most errors read off the queue before others get a turn.
    const DRAIN_MOST: usize = 64;

    pub(super) struct Watch {
        /// The socket again, by a descriptor of its own. `None`: the OS
        /// wouldn't report errors for it.
        fd: Option<AsyncFd<OwnedFd>>,
        /// It is an IPv6 socket.
        v6: bool,
        to: SocketAddr,
    }

    impl Watch {
        pub(super) fn new(socket: &UdpSocket, to: SocketAddr) -> Watch {
            // The reader first: errors are asked for only once something
            // is there to read them.
            let fd = socket.try_clone().and_then(|own| {
                // SAFETY: the `AsyncFd` owns the descriptor it watches
                // (an `OwnedFd`), so it stays open, and the same
                // socket, for as long as the `AsyncFd` lives.
                let watched = unsafe { AsyncFd::register_with_interest(OwnedFd::from(own), Interest::ERROR) };
                watched.map_err(io::Error::from)
            });
            let v6 = socket.local_addr().is_ok_and(|at| at.is_ipv6());
            let fd = fd.ok().filter(|fd| match report_errors(fd.as_raw_fd(), v6, true) {
                Ok(()) => true,
                Err(_) => {
                    // Asked for in part (an IPv6 socket's two options):
                    // not at all, then.
                    let _ = report_errors(fd.as_raw_fd(), v6, false);
                    false
                }
            });
            Watch { fd, v6, to }
        }

        pub(super) async fn said(&self) {
            let Some(fd) = &self.fd else { return std::future::pending().await };
            loop {
                let Ok(mut ready) = fd.ready(Interest::ERROR).await else { return std::future::pending().await };
                // The whole queue (it shares the socket's receive
                // buffer), a bounded number at a time: errors that keep
                // coming never keep everything else from running.
                loop {
                    let (mut said, mut emptied) = (false, false);
                    for _ in 0..DRAIN_MOST {
                        match next_error(fd.as_raw_fd()) {
                            Next::Empty => {
                                emptied = true;
                                break;
                            }
                            Next::Error(error) => said |= error.is_port_unreachable() && same(error.sent_to, self.to),
                            Next::Other => {}
                        }
                    }
                    if emptied {
                        ready.clear_ready_matching(Ready::ERROR);
                    }
                    // Answered before anything is waited for: nothing
                    // read is lost if this is dropped while it waits.
                    if said {
                        return;
                    }
                    if emptied {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            }
        }
    }

    impl Drop for Watch {
        /// Nobody reads its errors any more, so the socket stops being
        /// told them (it may live on: a connection kept by its path
        /// alone), and what waits unread is taken off its queue.
        fn drop(&mut self) {
            if let Some(fd) = &self.fd {
                let _ = report_errors(fd.as_raw_fd(), self.v6, false);
                for _ in 0..DRAIN_MOST {
                    if matches!(next_error(fd.as_raw_fd()), Next::Empty) {
                        break;
                    }
                }
            }
        }
    }

    /// What was next on a socket's error queue.
    enum Next {
        /// Nothing: the queue is empty.
        Empty,
        /// An error.
        Error(Queued),
        /// Something that carries no error we read (a timestamp, say).
        Other,
    }

    /// One error off a socket's error queue.
    pub(super) struct Queued {
        /// `SO_EE_ORIGIN_*`: who made it.
        pub(super) origin: u8,
        /// The ICMP type and code, for an ICMP origin.
        pub(super) kind: (u8, u8),
        /// Where the datagram it is about was sent.
        pub(super) sent_to: Option<SocketAddr>,
    }

    impl Queued {
        pub(super) fn is_port_unreachable(&self) -> bool {
            (self.origin == libc::SO_EE_ORIGIN_ICMP && self.kind == ICMP_PORT_UNREACHABLE)
                || (self.origin == libc::SO_EE_ORIGIN_ICMP6 && self.kind == ICMP6_PORT_UNREACHABLE)
        }
    }

    /// The same address and port, an IPv4 address mapped into IPv6 as IPv4.
    pub(super) fn same(a: Option<SocketAddr>, b: SocketAddr) -> bool {
        let plain = |addr: SocketAddr| match addr.ip() {
            IpAddr::V6(v6) => (v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4), addr.port()),
            v4 => (v4, addr.port()),
        };
        a.is_some_and(|a| plain(a) == plain(b))
    }

    /// Have ICMP errors for `fd`'s socket queued for it, or no longer:
    /// its family's, and IPv4's too on an IPv6 socket (`v6`), which may
    /// send to mapped addresses (refused on one that takes only IPv6,
    /// which then needs none).
    fn report_errors(fd: RawFd, v6: bool, on: bool) -> io::Result<()> {
        let set = |level: libc::c_int, option: libc::c_int| {
            let value = libc::c_int::from(on);
            // SAFETY: `value` is a c_int that outlives the call, and its
            // size is the length given.
            let done = unsafe {
                libc::setsockopt(
                    fd,
                    level,
                    option,
                    (&raw const value).cast(),
                    size_of::<libc::c_int>() as libc::socklen_t,
                )
            };
            if done == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
        };
        if v6 {
            set(libc::IPPROTO_IPV6, libc::IPV6_RECVERR)?;
            let _ = set(libc::IPPROTO_IP, libc::IP_RECVERR);
            Ok(())
        } else {
            set(libc::IPPROTO_IP, libc::IP_RECVERR)
        }
    }

    /// Take what is next off the error queue of `fd`'s socket. Never
    /// blocks.
    fn next_error(fd: RawFd) -> Next {
        /// Room for the control messages of one error (the error and the
        /// address of whoever sent it, about 50 bytes), aligned for them.
        #[repr(C)]
        union Control {
            _align: libc::cmsghdr,
            bytes: [u8; 512],
        }
        let mut control = Control { bytes: [0; 512] };
        // SAFETY: all zeroes is a valid sockaddr_storage and msghdr.
        let mut name: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_name = (&raw mut name).cast();
        msg.msg_namelen = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        msg.msg_control = (&raw mut control).cast();
        msg.msg_controllen = size_of::<Control>() as _;
        // No room for the datagram the error is about: it isn't wanted.
        // SAFETY: `msg` points at `name` and `control`, which outlive the
        // call, with their sizes; it has no data buffers.
        let got = unsafe { libc::recvmsg(fd, &raw mut msg, libc::MSG_ERRQUEUE | libc::MSG_DONTWAIT) };
        if got < 0 {
            return Next::Empty;
        }
        let mut found = None;
        // SAFETY: the kernel filled `msg`'s control buffer with whole
        // control messages; these walk them within `msg_controllen`.
        let mut header = unsafe { libc::CMSG_FIRSTHDR(&raw const msg) };
        while !header.is_null() {
            // SAFETY: `header` is non-null, inside the control buffer.
            let (level, kind, len) =
                unsafe { ((*header).cmsg_level, (*header).cmsg_type, (*header).cmsg_len as usize) };
            let is_error = (level == libc::IPPROTO_IP && kind == libc::IP_RECVERR)
                || (level == libc::IPPROTO_IPV6 && kind == libc::IPV6_RECVERR);
            // SAFETY: CMSG_LEN only computes a length.
            let holds_one = len >= unsafe { libc::CMSG_LEN(size_of::<libc::sock_extended_err>() as u32) } as usize;
            if is_error && holds_one {
                // SAFETY: the message's data is at least one
                // sock_extended_err long (just checked), read unaligned.
                let e = unsafe { libc::CMSG_DATA(header).cast::<libc::sock_extended_err>().read_unaligned() };
                found = Some(Queued { origin: e.ee_origin, kind: (e.ee_type, e.ee_code), sent_to: None });
            }
            // SAFETY: as for the first header.
            header = unsafe { libc::CMSG_NXTHDR(&raw const msg, header) };
        }
        // Something else was queued there: taken off, and the next read.
        let Some(mut found) = found else { return Next::Other };
        found.sent_to = address(&name, msg.msg_namelen as usize);
        Next::Error(found)
    }

    /// The address the kernel wrote into `name`, `len` bytes of it.
    pub(super) fn address(name: &libc::sockaddr_storage, len: usize) -> Option<SocketAddr> {
        match libc::c_int::from(name.ss_family) {
            libc::AF_INET if len >= size_of::<libc::sockaddr_in>() => {
                // SAFETY: an AF_INET address at least a sockaddr_in long,
                // inside a sockaddr_storage, which is aligned for it.
                let v4 = unsafe { &*std::ptr::from_ref(name).cast::<libc::sockaddr_in>() };
                Some(SocketAddr::new(
                    Ipv4Addr::from(u32::from_be(v4.sin_addr.s_addr)).into(),
                    u16::from_be(v4.sin_port),
                ))
            }
            libc::AF_INET6 if len >= size_of::<libc::sockaddr_in6>() => {
                // SAFETY: as above, for AF_INET6 and sockaddr_in6.
                let v6 = unsafe { &*std::ptr::from_ref(name).cast::<libc::sockaddr_in6>() };
                Some(SocketAddr::new(Ipv6Addr::from(v6.sin6_addr.s6_addr).into(), u16::from_be(v6.sin6_port)))
            }
            _ => None,
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;

#[cfg(not(target_os = "linux"))]
mod imp {
    use std::net::{SocketAddr, UdpSocket};

    pub(super) struct Watch;

    impl Watch {
        pub(super) fn new(_socket: &UdpSocket, _to: SocketAddr) -> Watch {
            Watch
        }

        pub(super) async fn said(&self) {
            std::future::pending().await
        }
    }
}
