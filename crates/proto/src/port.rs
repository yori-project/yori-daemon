//! A **port** of a terminal: a TCP port a program listens on, as its
//! machine's daemon reads it from its own system (product.md, "Port").

use crate::Program;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

/// The most ports told of one terminal, and in one answer to `Ports`: a
/// machine's programs rarely listen on more than a few, and a program that
/// opens thousands never grows a listing or an event past this.
pub const MAX_PORTS: usize = 256;

/// A TCP port a program listens on, at the address it listens at: an
/// unspecified address (`0.0.0.0`, `::`) is every address of its family.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Port {
    /// From 1 to 65535.
    pub port: u16,
    pub address: IpAddr,
    /// The process listening on this port (its short name, and its script
    /// when it is an interpreter), when known. Major 1's alone.
    #[serde(skip)]
    pub program: Option<Program>,
}

impl Port {
    /// A port at `address` with no process name attached.
    pub fn at(port: u16, address: IpAddr) -> Port {
        Port { port, address, program: None }
    }
}

impl std::fmt::Display for Port {
    /// `127.0.0.1:3000`, `[::]:3000`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::net::SocketAddr::new(self.address, self.port).fmt(f)
    }
}
