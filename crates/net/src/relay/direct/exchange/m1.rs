//! What one end tells the other of its addresses, in major 1: one `Said`
//! (`proto/yori/move/m1/`) a datagram, turned into Yori's own where it
//! arrives and checked there. A datagram that isn't one, or says what this
//! build doesn't know, is passed over; so is an address in it that this
//! build can't read, alone.

use super::{Said, ToldSocket};
use crate::wire::yori::r#move::m1 as wire;
use bytes::Bytes;
use prost::Message as _;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use wire::said::Said as Case;

/// `said` as its datagram.
pub(super) fn encode(said: &Said) -> Bytes {
    let case = match said {
        Said::Addresses { generation, sockets } => Case::Addresses(wire::Addresses {
            generation: *generation,
            sockets: sockets.iter().map(wire_socket).collect(),
        }),
        Said::Have { generation } => Case::Have(wire::Have { generation: *generation }),
    };
    Bytes::from(wire::Said { said: Some(case) }.encode_to_vec())
}

/// The datagram `bytes`, if it is one this build knows.
pub(super) fn decode(bytes: &[u8]) -> Option<Said> {
    match wire::Said::decode(bytes).ok()?.said? {
        Case::Addresses(told) => {
            let sockets = told.sockets.into_iter().map(socket).collect();
            Some(Said::Addresses { generation: told.generation, sockets })
        }
        Case::Have(have) => Some(Said::Have { generation: have.generation }),
    }
}

fn wire_socket(told: &ToldSocket) -> wire::ToldSocket {
    let addresses = told.addresses.iter().map(|a| wire_address(*a)).collect();
    wire::ToldSocket { socket: told.socket, addresses }
}

fn wire_address(at: SocketAddr) -> wire::SocketAddress {
    let ip = match at.ip() {
        IpAddr::V4(ip) => ip.octets().to_vec(),
        IpAddr::V6(ip) => ip.octets().to_vec(),
    };
    wire::SocketAddress { ip, port: u32::from(at.port()) }
}

/// A socket and the addresses of it this build can read: one it can't (a
/// later release's kind of address) is passed over alone, so the rest are
/// still tried.
fn socket(told: wire::ToldSocket) -> ToldSocket {
    let addresses = told.addresses.into_iter().filter_map(address).collect();
    ToldSocket { socket: told.socket, addresses }
}

/// An address, if its IP is 4 or 16 bytes and its port fits in 16 bits.
fn address(at: wire::SocketAddress) -> Option<SocketAddr> {
    let port = u16::try_from(at.port).ok()?;
    let ip = match at.ip.len() {
        4 => IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(at.ip).ok()?)),
        16 => IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(at.ip).ok()?)),
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

#[cfg(test)]
mod tests;
