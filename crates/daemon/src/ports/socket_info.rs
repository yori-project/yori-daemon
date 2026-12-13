//! What macOS's `proc_pidfdinfo(PROC_PIDFDSOCKETINFO)` says of a socket
//! (`struct socket_fdinfo`, from `<sys/proc_info.h>`), read at its fixed
//! offsets: whether it is a listening TCP socket, and its port. Pure, so it
//! is tested on any system; `os_macos` asks the kernel.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use yori_proto::Port;

/// `sizeof(struct socket_fdinfo)`: what the kernel fills.
pub(super) const SIZE: usize = 792;

/// Offsets into `struct socket_fdinfo`: its `proc_fileinfo` (24 bytes),
/// then the `socket_info`, whose `soi_proto` union holds the
/// `tcp_sockinfo`, which starts with its `in_sockinfo`.
const FAMILY: usize = 184;
const KIND: usize = 256;
const LOCAL_PORT: usize = 268;
const VERSION: usize = 288;
const LOCAL_ADDRESS: usize = 312;
/// IPv4's address is the last four bytes of the 16 an IPv6 one takes.
const LOCAL_ADDRESS_V4: usize = LOCAL_ADDRESS + 12;
const TCP_STATE: usize = 344;

const AF_INET: i32 = 2;
const AF_INET6: i32 = 30;
/// `SOCKINFO_TCP`: `soi_proto` holds a `tcp_sockinfo`.
const SOCKINFO_TCP: i32 = 2;
/// `TSI_S_LISTEN`.
const LISTENING: i32 = 1;
/// `INI_IPV6`, a bit of `insi_vflag`: an IPv6 socket (it may take IPv4
/// too).
const INI_IPV6: u8 = 0x2;

/// The port a socket listens on, if `info` (a `socket_fdinfo` as the
/// kernel filled it) says it is a listening TCP socket on a port.
pub(super) fn listening(info: &[u8; SIZE]) -> Option<Port> {
    let family = i32_at(info, FAMILY);
    if (family != AF_INET && family != AF_INET6)
        || i32_at(info, KIND) != SOCKINFO_TCP
        || i32_at(info, TCP_STATE) != LISTENING
    {
        return None;
    }
    // An int holding the port in network order, in its low two bytes.
    let port = u16::from_be_bytes([info[LOCAL_PORT], info[LOCAL_PORT + 1]]);
    let address = if info[VERSION] & INI_IPV6 != 0 {
        let bytes: [u8; 16] = info[LOCAL_ADDRESS..LOCAL_ADDRESS + 16].try_into().ok()?;
        IpAddr::V6(Ipv6Addr::from(bytes))
    } else {
        let bytes: [u8; 4] = info[LOCAL_ADDRESS_V4..LOCAL_ADDRESS_V4 + 4].try_into().ok()?;
        IpAddr::V4(Ipv4Addr::from(bytes))
    };
    (port != 0).then_some(Port::at(port, address))
}

/// The native-endian `int` at `at` (every Apple system is little-endian).
fn i32_at(info: &[u8; SIZE], at: usize) -> i32 {
    i32::from_le_bytes([info[at], info[at + 1], info[at + 2], info[at + 3]])
}

#[cfg(test)]
mod tests;
