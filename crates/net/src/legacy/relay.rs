//! Relays, as legacy's messages and addresses carry them: a relay's
//! address as text, a `y1:` address, and what takes a relayed connection
//! direct ([`direct`]).
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use serde::{Deserialize, Serialize};
use std::net::IpAddr;

pub mod direct;

/// The port a relay is on unless its address gives another.
pub const DEFAULT_PORT: u16 = 443;

/// What comes between a relay's host and its pin.
pub const PIN_MARK: char = '#';

/// What every `y1:` address starts with.
#[cfg(test)]
pub const KEY_ADDRESS_PREFIX: &str = "y1:";

/// What comes between the key and the relay in a `y1:` address.
#[cfg(test)]
pub const KEY_ADDRESS_AT: char = '@';

/// A relay's address as 0.1.1 encodes it: its text, the host, `:port`
/// unless it is 443, and `#` and the pin for a relay checked by its key
/// (`203.0.113.7:8443#sha256:<64 hex digits>`). Kept as that text, which
/// is what the bytes hold: reading it as an address is the reader's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RelayAddress(pub String);

impl RelayAddress {
    /// The text of the relay at `host` and `port`, with its pin's text if
    /// it has one: an IPv6 host in brackets, the port only when it isn't
    /// [`DEFAULT_PORT`].
    pub fn written(host: &str, port: u16, pin: Option<&str>) -> RelayAddress {
        let host = match host.parse::<IpAddr>() {
            Ok(IpAddr::V6(ip)) => format!("[{ip}]"),
            _ => host.to_string(),
        };
        let at = match port {
            DEFAULT_PORT => host,
            port => format!("{host}:{port}"),
        };
        RelayAddress(match pin {
            Some(pin) => format!("{at}{PIN_MARK}{pin}"),
            None => at,
        })
    }
}

/// The `y1:` address of the machine whose key's text is `key` at `relay`.
#[cfg(test)]
pub fn key_address(key: &str, relay: &RelayAddress) -> String {
    format!("{KEY_ADDRESS_PREFIX}{key}{KEY_ADDRESS_AT}{}", relay.0)
}
