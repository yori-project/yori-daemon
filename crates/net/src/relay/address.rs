//! Where a relay is, as it is written: `relay.example.org`, with its port when
//! it isn't 443 (`relay.example.org:8443`), and for a relay known by its pin
//! and not by a public name, the pin after a `#`
//! (`203.0.113.7:8443#sha256:<64 hex digits>`). No scheme: a relay
//! speaks its own protocol, not HTTP. This is the one form
//! `network.relay` in `config.toml`, a machine's entry in `trust.json`,
//! the pairing exchange and a `y1:` address ([`super::KeyAddress`]) all
//! use.

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::net::IpAddr;
use yori_relay_protocol::pin::Pin;

/// The port a relay is on, for UDP and TCP alike, unless its address
/// gives another.
pub const DEFAULT_PORT: u16 = 443;

/// What comes between a relay's host and its pin.
const PIN_MARK: char = '#';

/// A relay's host, its port and, for one checked by its key and not by
/// a web certificate for its name, its pin.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RelayAddress {
    /// A host name or an IP address.
    pub host: String,
    pub port: u16,
    pub pin: Option<Pin>,
}

impl RelayAddress {
    /// A relay's address as it is written.
    pub fn parse(text: &str) -> Result<RelayAddress> {
        let text = text.trim();
        if text.contains("://") {
            bail!("a relay is written as its host name, without a scheme: `relay.example.org`, not a URL");
        }
        let (at, pin) = match text.split_once(PIN_MARK) {
            Some((at, pin)) => (at, Some(Pin::parse(pin)?)),
            None => (text, None),
        };
        let (host, port) = crate::address::parse(at, DEFAULT_PORT).with_context(|| {
            format!("{at:?} isn't a relay (`relay.example.org`, with `:port` if it isn't {DEFAULT_PORT})")
        })?;
        Ok(RelayAddress { host, port, pin })
    }
}

impl RelayAddress {
    /// Where it is, as a person reads it: its host, with
    /// its port when it isn't 443, and never its pin
    /// (`relay.example.org`, `203.0.113.7:8443`).
    pub fn shown(&self) -> String {
        let host = match self.host.parse::<IpAddr>() {
            Ok(IpAddr::V6(ip)) => format!("[{ip}]"),
            _ => self.host.clone(),
        };
        match self.port {
            DEFAULT_PORT => host,
            port => format!("{host}:{port}"),
        }
    }
}

impl std::fmt::Display for RelayAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.shown())?;
        match &self.pin {
            Some(pin) => write!(f, "{PIN_MARK}{pin}"),
            None => Ok(()),
        }
    }
}

impl Serialize for RelayAddress {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for RelayAddress {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<RelayAddress, D::Error> {
        let text = String::deserialize(d)?;
        RelayAddress::parse(&text).map_err(|e| serde::de::Error::custom(format!("{e:#}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relay_is_written_as_its_host_with_its_port_and_pin_only_when_it_has_them() {
        let pin = format!("sha256:{}", "ab".repeat(32));
        let read = |text: &str| RelayAddress::parse(text).unwrap();
        let named = read("relay.example.org");
        assert_eq!((named.host.as_str(), named.port, named.pin), ("relay.example.org", 443, None));
        assert_eq!(named.to_string(), "relay.example.org");
        assert_eq!(read("relay.example.org:443").to_string(), "relay.example.org");
        assert_eq!(read(" relay.example.org:8443 ").to_string(), "relay.example.org:8443");
        let pinned = read(&format!("203.0.113.7:8443#{pin}"));
        assert_eq!((pinned.host.as_str(), pinned.port), ("203.0.113.7", 8443));
        assert_eq!(pinned.pin, Some(Pin::parse(&pin).unwrap()));
        assert_eq!(pinned.to_string(), format!("203.0.113.7:8443#{pin}"));
        assert_eq!(read(&format!("2001:db8::7#{pin}")).to_string(), format!("[2001:db8::7]#{pin}"));
        assert_eq!(read("[2001:db8::7]:8443").to_string(), "[2001:db8::7]:8443");
        assert_eq!(pinned.shown(), "203.0.113.7:8443", "never its pin");
        assert_eq!(read(&format!("2001:db8::7#{pin}")).shown(), "[2001:db8::7]");
        assert_eq!(named.shown(), "relay.example.org");
        for written in ["relay.example.org", "relay.example.org:8443", &format!("[2001:db8::7]:1#{pin}")] {
            assert_eq!(read(&read(written).to_string()), read(written), "{written}");
        }
    }

    #[test]
    fn what_isnt_a_relays_address_is_refused_saying_how_one_is_written() {
        for bad in ["", "https://relay.example.org", "relay.example.org/", "relay.example.org#", "a b", "relay:0"] {
            assert!(RelayAddress::parse(bad).is_err(), "{bad:?}");
        }
        let url = RelayAddress::parse("https://relay.example.org").unwrap_err().to_string();
        assert!(url.contains("without a scheme"), "{url}");
        let pin = RelayAddress::parse("relay.example.org#sha256:12").unwrap_err().to_string();
        assert!(pin.contains("64 hex digits"), "{pin}");
    }

    #[test]
    fn a_relay_is_kept_as_its_text() {
        let relay = RelayAddress::parse("relay.example.org:8443").unwrap();
        assert_eq!(serde_json::to_string(&relay).unwrap(), "\"relay.example.org:8443\"");
        assert_eq!(serde_json::from_str::<RelayAddress>("\"relay.example.org:8443\"").unwrap(), relay);
        assert!(serde_json::from_str::<RelayAddress>("\"https://relay.example.org\"").is_err());
    }
}
