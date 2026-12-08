//! Linux's routing netlink (`NETLINK_ROUTE`, rtnetlink(7)), as both the
//! hearing of the system's changes ([`super::network_events`]) and the
//! reading of its networks ([`super::network_state`]) use it: a socket,
//! a datagram from the kernel, and the messages and attributes in one.
//! Each read holds whole messages: a header, then the fixed part of a
//! link's, address's, route's or neighbour's message, then its
//! attributes. Only what the kernel sends counts: a message from another
//! process (a sender whose port isn't 0) is passed over.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};

/// A message's header (`struct nlmsghdr`), and each message's and
/// attribute's alignment.
pub(crate) const HEADER: usize = 16;
pub(crate) const ALIGN: usize = 4;

/// A routing netlink socket bound in `groups`, of the kind `flags` add.
pub(crate) fn bound(flags: i32, groups: u32) -> io::Result<OwnedFd> {
    let kind = libc::SOCK_RAW | libc::SOCK_CLOEXEC | flags;
    // SAFETY: `socket` takes no pointers; a negative result is an error.
    let raw = unsafe { libc::socket(libc::AF_NETLINK, kind, libc::NETLINK_ROUTE) };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` is a descriptor just opened, owned by nothing else.
    let socket = unsafe { OwnedFd::from_raw_fd(raw) };
    let mut address = kernel();
    address.nl_groups = groups;
    let size = std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t;
    // SAFETY: `address` is a `sockaddr_nl` of `size` bytes, alive for the call.
    let bound = unsafe { libc::bind(socket.as_raw_fd(), (&raw const address).cast(), size) };
    if bound < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(socket)
}

/// The netlink address of the kernel (port 0), and of no group.
pub(crate) fn kernel() -> libc::sockaddr_nl {
    // SAFETY: `sockaddr_nl` is plain integers, for which zero is valid.
    let mut address: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    address.nl_family = libc::AF_NETLINK as libc::sa_family_t;
    address
}

/// Read one datagram from `socket` into `buf`: how many bytes, or `None`
/// for one another process sent, which says nothing of the system.
pub(crate) fn receive(socket: &OwnedFd, buf: &mut [u8]) -> io::Result<Option<usize>> {
    let mut from = kernel();
    let mut size = std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t;
    // SAFETY: `buf` is valid for `buf.len()` bytes, and `from` for `size`,
    // both alive for the call.
    let n = unsafe {
        libc::recvfrom(socket.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0, (&raw mut from).cast(), &mut size)
    };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((from.nl_pid == 0).then_some(n as usize))
}

/// One message: its type, its flags, and its body.
pub(crate) struct Message<'a> {
    pub kind: u16,
    pub flags: u16,
    pub body: &'a [u8],
}

/// Each message in `bytes`; one cut short ends them.
pub(crate) fn messages(bytes: &[u8]) -> impl Iterator<Item = Message<'_>> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let header = bytes.get(at..at + HEADER)?;
        let len = u32::from_ne_bytes(header[0..4].try_into().unwrap()) as usize;
        let body = bytes.get(at + HEADER..at + len).filter(|_| len >= HEADER)?;
        at += len.next_multiple_of(ALIGN);
        let (kind, flags) = (u16::from_ne_bytes([header[4], header[5]]), u16::from_ne_bytes([header[6], header[7]]));
        Some(Message { kind, flags, body })
    })
}

/// The attributes (`struct rtattr`) in `bytes`: each one's kind and data.
pub(crate) fn attributes(mut bytes: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    std::iter::from_fn(move || {
        let len = usize::from(u16::from_ne_bytes(bytes.get(0..2)?.try_into().unwrap()));
        let kind = u16::from_ne_bytes(bytes.get(2..4)?.try_into().unwrap());
        let data = bytes.get(4..len).filter(|_| len >= 4)?;
        bytes = bytes.get(len.next_multiple_of(ALIGN)..).unwrap_or_default();
        Some((kind, data))
    })
}

/// The IP address of `family` in `data`.
pub(crate) fn ip(family: u8, data: &[u8]) -> Option<IpAddr> {
    match i32::from(family) {
        libc::AF_INET => Some(Ipv4Addr::from(<[u8; 4]>::try_from(data.get(..4)?).unwrap()).into()),
        libc::AF_INET6 => Some(Ipv6Addr::from(<[u8; 16]>::try_from(data.get(..16)?).unwrap()).into()),
        _ => None,
    }
}

/// A `u32` attribute's value.
pub(crate) fn u32_of(data: &[u8]) -> Option<u32> {
    Some(u32::from_ne_bytes(data.get(..4)?.try_into().unwrap()))
}

/// A message's bytes, for tests: of `kind`, whose body is `fixed` then
/// `attributes`.
#[cfg(test)]
pub(crate) fn message(kind: u16, fixed: &[u8], attributes: &[(u16, &[u8])]) -> Vec<u8> {
    let mut body = fixed.to_vec();
    for (attribute, data) in attributes {
        body.extend_from_slice(&(4 + data.len() as u16).to_ne_bytes());
        body.extend_from_slice(&attribute.to_ne_bytes());
        body.extend_from_slice(data);
        body.resize(body.len().next_multiple_of(ALIGN), 0);
    }
    let mut bytes = ((HEADER + body.len()) as u32).to_ne_bytes().to_vec();
    bytes.extend_from_slice(&kind.to_ne_bytes());
    bytes.resize(HEADER, 0);
    bytes.extend(body);
    bytes
}
