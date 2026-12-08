//! Linux: a routing netlink socket (`crate::platform::netlink`) in the
//! groups of link, address, route and neighbour changes, and of the ND
//! options of router advertisements the kernel passes on (a NAT64 prefix,
//! PREF64, is heard only there). Its receive buffer is enlarged, so a
//! burst (a container starting, a network coming up) is seldom dropped; a
//! word dropped anyway (`ENOBUFS`) still wakes a look. Only what the
//! kernel sends counts.

use crate::platform::netlink;
use crate::relay::direct::system_networks::nat64::{Advertised, pref64};
use std::io;
use std::os::fd::{AsRawFd as _, OwnedFd};

/// The groups heard: links, IPv4 and IPv6 addresses and routes,
/// neighbours (a router's hardware address), and router advertisements'
/// ND options (`RTNLGRP_ND_USEROPT`, a group's bit being one below its
/// number).
const GROUPS: u32 = (libc::RTMGRP_LINK
    | libc::RTMGRP_IPV4_IFADDR
    | libc::RTMGRP_IPV6_IFADDR
    | libc::RTMGRP_IPV4_ROUTE
    | libc::RTMGRP_IPV6_ROUTE
    | libc::RTMGRP_NEIGH) as u32
    | 1 << (libc::RTNLGRP_ND_USEROPT - 1);

/// The fixed part of an ND user option message (`nduseroptmsg`), and the
/// ICMPv6 type of a router advertisement.
const USEROPT: usize = 16;
const ROUTER_ADVERTISEMENT: u8 = 134;

/// The receive buffer asked for.
const BUFFER: libc::c_int = 4 * 1024 * 1024;

/// A non-blocking socket in [`GROUPS`], with a buffer enlarged as far as
/// the system lets this process.
pub(super) fn socket() -> io::Result<OwnedFd> {
    let socket = netlink::bound(libc::SOCK_NONBLOCK, GROUPS)?;
    // Past `rmem_max` only with the network's privileges; without them
    // the most the system allows.
    if !set_buffer(&socket, libc::SO_RCVBUFFORCE) {
        set_buffer(&socket, libc::SO_RCVBUF);
    }
    Ok(socket)
}

/// Ask for [`BUFFER`] with `option`: whether it was taken.
fn set_buffer(socket: &OwnedFd, option: libc::c_int) -> bool {
    let (buffer, size) = (BUFFER, std::mem::size_of::<libc::c_int>() as libc::socklen_t);
    // SAFETY: `buffer` is a `c_int` of `size` bytes, alive for the call.
    let set =
        unsafe { libc::setsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, option, (&raw const buffer).cast(), size) };
    set == 0
}

/// The NAT64 prefixes routers advertised among the kernel's messages in
/// `bytes`: each ND user option message of a router advertisement, its
/// interface and the PREF64 among its options.
pub(super) fn advertised(bytes: &[u8]) -> Vec<Advertised> {
    let user_options = netlink::messages(bytes).filter(|message| message.kind == libc::RTM_NEWNDUSEROPT);
    user_options.filter_map(|message| advertised_in(message.body)).collect()
}

fn advertised_in(body: &[u8]) -> Option<Advertised> {
    let fixed = body.get(..USEROPT)?;
    let options_len = usize::from(u16::from_ne_bytes([fixed[2], fixed[3]]));
    let index = u32::try_from(i32::from_ne_bytes(fixed[4..8].try_into().unwrap())).ok()?;
    if fixed[8] != ROUTER_ADVERTISEMENT {
        return None;
    }
    let pref64 = pref64(body.get(USEROPT..USEROPT + options_len)?)?;
    Some(Advertised { index, pref64 })
}

/// Read one datagram from `socket` into `buf`: how many bytes, or `None`
/// for one another process sent.
pub(super) fn receive(socket: &OwnedFd, buf: &mut [u8]) -> io::Result<Option<usize>> {
    netlink::receive(socket, buf)
}

#[cfg(test)]
mod tests;
