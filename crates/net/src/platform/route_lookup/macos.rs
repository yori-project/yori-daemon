//! macOS: one routing socket lookup (`RTM_GET`) for the destination,
//! scoped to the interface of the address a packet goes from
//! (`RTF_IFSCOPE`, `rtm_index`), as `route -n get -ifscope` asks: macOS
//! sends a packet from a bound address out of that address's own
//! interface, so the route that interface has there is the one it
//! takes. None (the lookup refused), or one that rejects or drops, is no
//! way out by it; one that delivers on this machine (`RTF_LOCAL`) never
//! leaves it. A lookup that fails otherwise, or whose answer doesn't come
//! in time among the socket's other messages, answers nothing.
//!
//! The message's layout is written here, as `network_state`'s is, so it is
//! written, read and tested the same on every system; on macOS it is
//! checked against the headers' as it is built.

use std::net::IpAddr;

/// The routing messages' version (`RTM_VERSION`) and the lookup's type.
const VERSION: u8 = 5;
pub(in crate::platform) const GET: u8 = 0x4;

/// The header's length and where each field written or read is.
const HEADER: usize = 92;
const INDEX: usize = 4;
const FLAGS: usize = 8;
const ADDRS: usize = 12;
pub(in crate::platform) const PID: usize = 16;
const SEQ: usize = 20;
const ERRNO: usize = 24;

// Route flags (`RTF_*`) and the destination's bit (`RTA_DST`).
const UP: i32 = 0x1;
const GATEWAY: i32 = 0x2;
const HOST: i32 = 0x4;
const REJECT: i32 = 0x8;
const BLACKHOLE: i32 = 0x1000;
const STATIC: i32 = 0x800;
const LOCAL: i32 = 0x20_0000;
const INTERFACE_SCOPE: i32 = 0x100_0000;
const DESTINATION: i32 = 0x1;

// Address families (`AF_*`) and their socket addresses' lengths.
const INET: u8 = 2;
const INET6: u8 = 30;
const INET_LEN: u8 = 16;
const INET6_LEN: u8 = 28;

#[cfg(target_os = "macos")]
const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<libc::rt_msghdr>() == HEADER);
    assert!(offset_of!(libc::rt_msghdr, rtm_index) == INDEX);
    assert!(offset_of!(libc::rt_msghdr, rtm_flags) == FLAGS);
    assert!(offset_of!(libc::rt_msghdr, rtm_addrs) == ADDRS);
    assert!(offset_of!(libc::rt_msghdr, rtm_pid) == PID);
    assert!(offset_of!(libc::rt_msghdr, rtm_seq) == SEQ);
    assert!(offset_of!(libc::rt_msghdr, rtm_errno) == ERRNO);
    assert!(libc::RTM_VERSION as u8 == VERSION && libc::RTM_GET as u8 == GET);
    assert!(libc::RTF_IFSCOPE == INTERFACE_SCOPE && libc::RTF_REJECT == REJECT && libc::RTF_BLACKHOLE == BLACKHOLE);
    assert!(libc::RTF_LOCAL == LOCAL);
    assert!(libc::RTA_DST == DESTINATION);
    assert!(size_of::<libc::sockaddr_in>() == INET_LEN as usize);
    assert!(size_of::<libc::sockaddr_in6>() == INET6_LEN as usize);
};

/// Whether a packet to `to` out of the interface numbered `index` has a
/// route there that delivers it: `None` when the system didn't answer.
#[cfg(target_os = "macos")]
pub(super) fn leaves_by(index: u32, to: IpAddr) -> Option<bool> {
    system::ask(index, to).ok()
}

/// The lookup of `to` scoped to the interface `index`, numbered `seq`.
fn request(to: IpAddr, index: u32, seq: i32) -> Vec<u8> {
    let destination = socket_address(to);
    let mut message = vec![0u8; HEADER];
    message[0..2].copy_from_slice(&((HEADER + destination.len()) as u16).to_ne_bytes());
    (message[2], message[3]) = (VERSION, GET);
    message[INDEX..INDEX + 2].copy_from_slice(&(index as u16).to_ne_bytes());
    let flags = UP | GATEWAY | HOST | STATIC | INTERFACE_SCOPE;
    message[FLAGS..FLAGS + 4].copy_from_slice(&flags.to_ne_bytes());
    message[ADDRS..ADDRS + 4].copy_from_slice(&DESTINATION.to_ne_bytes());
    message[SEQ..SEQ + 4].copy_from_slice(&seq.to_ne_bytes());
    message.extend(destination);
    message
}

/// `ip` as a socket address (`sockaddr_in`, `sockaddr_in6`).
fn socket_address(ip: IpAddr) -> Vec<u8> {
    match ip {
        IpAddr::V4(v4) => {
            let mut address = vec![INET_LEN, INET, 0, 0];
            address.extend(v4.octets());
            address.resize(usize::from(INET_LEN), 0);
            address
        }
        IpAddr::V6(v6) => {
            let mut address = vec![INET6_LEN, INET6, 0, 0, 0, 0, 0, 0];
            address.extend(v6.octets());
            address.resize(usize::from(INET6_LEN), 0);
            address
        }
    }
}

/// What the message `bytes` answers of the lookup `seq` this process
/// (`pid`) made out of the interface `index`: `None` when it is another's,
/// else whether the route delivers by that interface, or on this machine.
fn answers(bytes: &[u8], seq: i32, pid: i32, index: u32) -> Option<bool> {
    let field = |at: usize| Some(i32::from_ne_bytes(bytes.get(at..at + 4)?.try_into().unwrap()));
    if *bytes.get(3)? != GET || field(SEQ)? != seq || field(PID)? != pid {
        return None;
    }
    let answered_index = u32::from(u16::from_ne_bytes(bytes.get(INDEX..INDEX + 2)?.try_into().unwrap()));
    Some(field(ERRNO)? == 0 && delivers(field(FLAGS)?, answered_index == index))
}

/// Whether a route with `flags` delivers: up, neither rejecting nor
/// dropping, and by the interface asked about (`on_index`) or on this
/// machine itself.
fn delivers(flags: i32, on_index: bool) -> bool {
    let up = flags & UP != 0 && flags & (REJECT | BLACKHOLE) == 0;
    up && (on_index || flags & LOCAL != 0)
}

#[cfg(target_os = "macos")]
mod system {
    use super::{answers, request};
    use std::io;
    use std::net::IpAddr;
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};

    /// The longest the system takes to answer, in seconds, and how many
    /// messages of others' are passed over before giving up.
    const ANSWER_WITHIN_SECONDS: libc::time_t = 1;
    const OTHERS_MOST: usize = 64;

    /// Ask the lookup of `to` scoped to the interface `index`. `Ok(false)`:
    /// the system has no route there (it refuses the lookup).
    pub(super) fn ask(index: u32, to: IpAddr) -> io::Result<bool> {
        let socket = routing_socket()?;
        // SAFETY: `getpid` takes nothing and can't fail.
        let pid = unsafe { libc::getpid() };
        let seq = 1;
        let message = request(to, index, seq);
        // SAFETY: `message` is valid for its length, alive for the call.
        let written = unsafe { libc::write(socket.as_raw_fd(), message.as_ptr().cast(), message.len()) };
        if written < 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(libc::ESRCH) { Ok(false) } else { Err(error) };
        }
        let mut buf = vec![0u8; 2048];
        for _ in 0..OTHERS_MOST {
            // SAFETY: `buf` is valid for its length, alive for the call.
            let n = unsafe { libc::read(socket.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n < 0 {
                return Err(io::Error::last_os_error());
            }
            if let Some(answer) = answers(&buf[..n as usize], seq, pid, index) {
                return Ok(answer);
            }
        }
        Err(io::Error::other("the system's answer never came among the routing socket's messages"))
    }

    fn routing_socket() -> io::Result<OwnedFd> {
        // SAFETY: `socket` takes no pointers; a negative result is an error.
        let raw = unsafe { libc::socket(libc::PF_ROUTE, libc::SOCK_RAW, libc::AF_UNSPEC) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a descriptor just opened, owned by nothing else.
        let socket = unsafe { OwnedFd::from_raw_fd(raw) };
        let within = libc::timeval { tv_sec: ANSWER_WITHIN_SECONDS, tv_usec: 0 };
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lookup_is_scoped_to_the_interface_and_names_the_destination() {
        let message = request(IpAddr::from([198, 51, 100, 1]), 4, 9);
        assert_eq!(message.len(), HEADER + usize::from(INET_LEN));
        assert_eq!(usize::from(u16::from_ne_bytes([message[0], message[1]])), message.len());
        assert_eq!((message[2], message[3]), (VERSION, GET));
        assert_eq!(u16::from_ne_bytes([message[INDEX], message[INDEX + 1]]), 4);
        let flags = i32::from_ne_bytes(message[FLAGS..FLAGS + 4].try_into().unwrap());
        assert_ne!(flags & INTERFACE_SCOPE, 0);
        assert_eq!(&message[HEADER..HEADER + 8], &[INET_LEN, INET, 0, 0, 198, 51, 100, 1]);
        let v6 = request("2001:db8::1".parse().unwrap(), 4, 9);
        assert_eq!(&v6[HEADER..HEADER + 2], &[INET6_LEN, INET6]);
        assert_eq!(v6[HEADER + 8..HEADER + 24], "2001:db8::1".parse::<std::net::Ipv6Addr>().unwrap().octets());
    }

    #[test]
    fn only_this_lookup_s_answer_counts_and_one_that_rejects_or_drops_delivers_nothing() {
        let answer = |seq: i32, pid: i32, index: u16, flags: i32| {
            let mut message = request(IpAddr::from([198, 51, 100, 1]), u32::from(index), seq);
            message[INDEX..INDEX + 2].copy_from_slice(&index.to_ne_bytes());
            message[FLAGS..FLAGS + 4].copy_from_slice(&flags.to_ne_bytes());
            message[PID..PID + 4].copy_from_slice(&pid.to_ne_bytes());
            message
        };
        assert_eq!(answers(&answer(9, 70, 4, UP | GATEWAY), 9, 70, 4), Some(true));
        assert_eq!(answers(&answer(8, 70, 4, UP), 9, 70, 4), None, "another lookup");
        assert_eq!(answers(&answer(9, 71, 4, UP), 9, 70, 4), None, "another process's");
        assert_eq!(answers(&answer(9, 70, 5, UP), 9, 70, 4), Some(false), "another interface");
        assert_eq!(answers(&answer(9, 70, 1, UP | LOCAL), 9, 70, 4), Some(true), "delivered here");
        assert_eq!(answers(&answer(9, 70, 4, UP | REJECT), 9, 70, 4), Some(false));
        assert_eq!(answers(&answer(9, 70, 4, UP | BLACKHOLE), 9, 70, 4), Some(false));
    }
}
