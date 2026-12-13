//! The bytes of the kernel's socket diagnostics (netlink `sock_diag`) on
//! Linux: the request for every listening TCP socket of one address family,
//! and the sockets its answer lists, each with its inode and owner. Pure:
//! reading and writing the netlink socket is `os_linux`'s.

use super::inodes::Listening;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use yori_proto::Port;

/// `AF_INET` and `AF_INET6`, as the kernel numbers them on Linux.
pub(super) const FAMILIES: [u8; 2] = [2, 10];
const AF_INET: u8 = 2;
const AF_INET6: u8 = 10;
const IPPROTO_TCP: u8 = 6;
/// The message type that asks for one family's sockets.
const SOCK_DIAG_BY_FAMILY: u16 = 20;
/// `NLM_F_REQUEST | NLM_F_DUMP`: every socket that matches, not one.
const DUMP_REQUEST: u16 = 0x1 | 0x300;
const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
/// `TCP_LISTEN`, as a bit of the states asked for.
const TCP_LISTEN: u32 = 10;

/// A netlink message's header: length, type, flags, sequence, port id.
const HEADER: usize = 16;
/// `inet_diag_req_v2`: family, protocol, extensions, padding, the states
/// asked for, and a socket id (48 bytes) left empty.
const REQUEST: usize = 56;
/// `inet_diag_msg`, as far as the inode, its last field.
const MESSAGE: usize = 72;

/// The request for every listening TCP socket of `family`, numbered `seq`.
pub(super) fn request(family: u8, seq: u32) -> Vec<u8> {
    let len = u32::try_from(HEADER + REQUEST).unwrap_or(u32::MAX);
    let mut bytes = Vec::with_capacity(HEADER + REQUEST);
    bytes.extend_from_slice(&len.to_ne_bytes());
    bytes.extend_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
    bytes.extend_from_slice(&DUMP_REQUEST.to_ne_bytes());
    bytes.extend_from_slice(&seq.to_ne_bytes());
    bytes.extend_from_slice(&0u32.to_ne_bytes());
    bytes.extend_from_slice(&[family, IPPROTO_TCP, 0, 0]);
    bytes.extend_from_slice(&(1u32 << TCP_LISTEN).to_ne_bytes());
    bytes.resize(HEADER + REQUEST, 0);
    bytes
}

/// What one datagram of the answer said.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Answer {
    pub(super) sockets: Vec<Listening>,
    /// The dump is over: nothing more comes for this request.
    pub(super) done: bool,
}

/// The listening sockets one datagram of the answer lists. An error the
/// kernel answers with, or a message cut short, is an error: what was
/// read can't be told whole.
pub(super) fn answer(mut datagram: &[u8]) -> std::io::Result<Answer> {
    let mut answer = Answer::default();
    while datagram.len() >= HEADER {
        let len = usize::try_from(u32_at(datagram, 0)).unwrap_or(usize::MAX);
        if len < HEADER || len > datagram.len() {
            return Err(cut_short());
        }
        let body = &datagram[HEADER..len];
        match u16::from_ne_bytes([datagram[4], datagram[5]]) {
            NLMSG_DONE => answer.done = true,
            NLMSG_ERROR => return Err(refused(body)),
            _ => answer.sockets.extend(socket(body)?),
        }
        // Each message starts on four bytes.
        datagram = datagram.get(len.next_multiple_of(4)..).unwrap_or_default();
    }
    Ok(answer)
}

/// One `inet_diag_msg`: a listening socket, unless it isn't a TCP socket
/// listening on a family this asks for (never, but the kernel's word isn't
/// taken blindly) or on port 0.
fn socket(body: &[u8]) -> std::io::Result<Option<Listening>> {
    if body.len() < MESSAGE {
        return Err(cut_short());
    }
    let address: [u8; 16] = body[8..24].try_into().unwrap_or_default();
    let address = match body[0] {
        AF_INET => IpAddr::V4(Ipv4Addr::new(address[0], address[1], address[2], address[3])),
        AF_INET6 => IpAddr::V6(Ipv6Addr::from(address)),
        _ => return Ok(None),
    };
    // The port is in network order.
    let port = u16::from_be_bytes([body[4], body[5]]);
    if port == 0 || u32::from(body[1]) != TCP_LISTEN {
        return Ok(None);
    }
    let (uid, inode) = (u32_at(body, 64), u32_at(body, 68));
    Ok(Some(Listening { inode: inode.into(), uid, port: Port::at(port, address) }))
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_ne_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn cut_short() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, "the kernel's socket diagnostics came cut short")
}

/// The error a `NLMSG_ERROR` carries (a negative errno), or one saying it
/// carried none readable.
fn refused(body: &[u8]) -> std::io::Error {
    match body.first_chunk::<4>().map(|b| i32::from_ne_bytes(*b)) {
        Some(errno) if errno < 0 => std::io::Error::from_raw_os_error(-errno),
        _ => std::io::Error::other("the kernel's socket diagnostics answered with an error"),
    }
}

#[cfg(test)]
mod tests;
