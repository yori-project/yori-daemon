//! What takes a relayed connection direct: what one end tells the other
//! of its addresses, inside the connection, each a QUIC datagram of the
//! connection itself, and the probes that try a path ([`probe`]).
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

#[cfg(test)]
pub mod probe;

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

/// One datagram's worth.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Said {
    Addresses { generation: u32, sockets: Vec<ToldSocket> },
    Have { generation: u32 },
}

/// One socket of an end's, by its number, and the addresses it answers at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToldSocket {
    pub socket: u32,
    pub addresses: Vec<SocketAddr>,
}

impl Said {
    /// The datagram.
    pub fn encode(&self) -> Bytes {
        Bytes::from(postcard::to_stdvec(self).expect("addresses always encode"))
    }

    /// `bytes` as one, if they are.
    pub fn decode(bytes: &[u8]) -> Option<Said> {
        postcard::from_bytes(bytes).ok()
    }
}
