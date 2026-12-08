//! Linux: one routing netlink request (`RTM_GETROUTE`) for the route a
//! packet from a source to a destination takes, on a socket of its own,
//! and what the kernel's answer says: delivered here (`RTN_LOCAL`), or out
//! of an interface (`RTA_OIF`). A source that isn't this machine's, or a
//! destination with no route, is answered with an error: no route. A
//! request that can't be made or isn't answered in time is an error of
//! its own: the kernel said nothing.

use crate::platform::netlink::{self, attributes, u32_of};
use std::io;
use std::net::IpAddr;
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::time::Duration;

/// The fixed part of a route's message (`rtmsg`).
const ROUTE: usize = 12;

/// The longest the kernel takes to answer.
const ANSWER_WITHIN: Duration = Duration::from_secs(1);

/// The route a packet from `from` to `to` takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route {
    /// Delivered on this machine: it never leaves.
    Local,
    /// Out of the interface numbered so.
    Out(u32),
}

impl Route {
    /// Whether a packet on it leaves by the interface `index`, or not at
    /// all.
    pub(super) fn leaves_by(self, index: u32) -> bool {
        match self {
            Route::Local => true,
            Route::Out(out) => out == index,
        }
    }
}

/// The route a packet from `from` to `to`, of one family, takes: `None`
/// with none. `Err`: the kernel couldn't be asked, or didn't answer in
/// time.
pub(super) fn route(from: IpAddr, to: IpAddr) -> io::Result<Option<Route>> {
    let socket = asking_socket()?;
    send(&socket, &request(from, to))?;
    let mut buf = vec![0u8; 8 * 1024];
    loop {
        let Some(n) = netlink::receive(&socket, &mut buf)? else { continue };
        return Ok(answered(&buf[..n]));
    }
}

/// A routing netlink socket whose reads give up after [`ANSWER_WITHIN`].
fn asking_socket() -> io::Result<OwnedFd> {
    let socket = netlink::bound(0, 0)?;
    let within = libc::timeval { tv_sec: ANSWER_WITHIN.as_secs() as _, tv_usec: 0 };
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

/// The request for the route from `from` to `to`, both of one family.
fn request(from: IpAddr, to: IpAddr) -> Vec<u8> {
    let (family, bits, from, to) = match (from, to) {
        (IpAddr::V4(from), IpAddr::V4(to)) => (libc::AF_INET, 32, from.octets().to_vec(), to.octets().to_vec()),
        (from, to) => (libc::AF_INET6, 128, v6_octets(from), v6_octets(to)),
    };
    let mut fixed = [0u8; ROUTE];
    (fixed[0], fixed[1], fixed[2]) = (family as u8, bits, bits);
    let mut body = fixed.to_vec();
    for (kind, data) in [(libc::RTA_DST, to), (libc::RTA_SRC, from)] {
        body.extend_from_slice(&(4 + data.len() as u16).to_ne_bytes());
        body.extend_from_slice(&kind.to_ne_bytes());
        body.extend_from_slice(&data);
        body.resize(body.len().next_multiple_of(netlink::ALIGN), 0);
    }
    let len = netlink::HEADER + body.len();
    let mut request = vec![0u8; netlink::HEADER];
    request[0..4].copy_from_slice(&(len as u32).to_ne_bytes());
    request[4..6].copy_from_slice(&libc::RTM_GETROUTE.to_ne_bytes());
    request[6..8].copy_from_slice(&(libc::NLM_F_REQUEST as u16).to_ne_bytes());
    request[8..12].copy_from_slice(&1u32.to_ne_bytes());
    request.extend(body);
    request
}

fn v6_octets(ip: IpAddr) -> Vec<u8> {
    match ip {
        IpAddr::V6(v6) => v6.octets().to_vec(),
        IpAddr::V4(v4) => v4.to_ipv6_mapped().octets().to_vec(),
    }
}

/// Send `request` to the kernel on `socket`.
fn send(socket: &OwnedFd, request: &[u8]) -> io::Result<()> {
    let to = netlink::kernel();
    let size = std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t;
    // SAFETY: `request` is valid for its length and `to` for `size`, both
    // alive for the call.
    let sent = unsafe {
        libc::sendto(socket.as_raw_fd(), request.as_ptr().cast(), request.len(), 0, (&raw const to).cast(), size)
    };
    if sent < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// The route in the kernel's answer `bytes`: `None` for an error, or a
/// route out of no interface.
fn answered(bytes: &[u8]) -> Option<Route> {
    let message = netlink::messages(bytes).next()?;
    let fixed = message.body.get(..ROUTE).filter(|_| message.kind == libc::RTM_NEWROUTE)?;
    if fixed[7] == libc::RTN_LOCAL {
        return Some(Route::Local);
    }
    let attributes = attributes(&message.body[ROUTE..]);
    attributes.filter(|(kind, _)| *kind == libc::RTA_OIF).find_map(|(_, data)| u32_of(data)).map(Route::Out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::netlink::message;

    #[test]
    fn the_request_names_the_destination_and_the_source_whole() {
        let request = request(IpAddr::from([192, 0, 2, 7]), IpAddr::from([198, 51, 100, 1]));
        let read = netlink::messages(&request).next().unwrap();
        assert_eq!(read.kind, libc::RTM_GETROUTE);
        assert_eq!(&read.body[..3], &[libc::AF_INET as u8, 32, 32]);
        let said: Vec<(u16, Vec<u8>)> = attributes(&read.body[ROUTE..]).map(|(k, d)| (k, d.to_vec())).collect();
        assert_eq!(said, [(libc::RTA_DST, vec![198, 51, 100, 1]), (libc::RTA_SRC, vec![192, 0, 2, 7])]);
    }

    #[test]
    fn the_answer_s_interface_is_read_a_local_delivery_is_none_s_and_an_error_has_none() {
        let mut fixed = [0; ROUTE];
        fixed[7] = libc::RTN_UNICAST;
        let route = message(libc::RTM_NEWROUTE, &fixed, &[(libc::RTA_OIF, &7u32.to_ne_bytes())]);
        assert_eq!(answered(&route), Some(Route::Out(7)));
        fixed[7] = libc::RTN_LOCAL;
        let local = message(libc::RTM_NEWROUTE, &fixed, &[(libc::RTA_OIF, &1u32.to_ne_bytes())]);
        assert_eq!(answered(&local), Some(Route::Local));
        assert!(Route::Local.leaves_by(7) && Route::Out(7).leaves_by(7) && !Route::Out(1).leaves_by(7));
        let error = message(libc::NLMSG_ERROR as u16, &(-libc::ENETUNREACH).to_ne_bytes(), &[]);
        assert_eq!(answered(&error), None);
    }

    #[test]
    fn loopback_to_itself_is_delivered_here_and_a_source_not_here_has_no_route() {
        let loopback = IpAddr::from([127, 0, 0, 1]);
        assert_eq!(route(loopback, loopback).unwrap(), Some(Route::Local));
        assert_eq!(route(IpAddr::from([192, 0, 2, 250]), IpAddr::from([198, 51, 100, 1])).unwrap(), None);
    }
}
