//! A `y1:` address: a machine's whole key and the relay
//! it listens at, `y1:<key>@<relay>`, which `yori pair` and `yori
//! invite` show for someone outside the machine's networks and `yori
//! pair` and `yori join --at` take. The key in it is where to dial, not
//! whom to trust: the six digits both people compare still decide.

use super::RelayAddress;
use crate::key::PublicKey;
use anyhow::{Context as _, Result};

/// What every such address starts with: the `1` is the form's version.
const PREFIX: &str = "y1:";

/// What comes between the key and the relay.
const AT: char = '@';

/// A machine, by its key, at the relay it listens at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyAddress {
    pub key: PublicKey,
    pub relay: RelayAddress,
}

impl KeyAddress {
    /// `text` as a `y1:` address, if it starts as one: `None` for
    /// anything else (a host name, an IP address), which is not this
    /// module's to read.
    pub fn read(text: &str) -> Option<Result<KeyAddress>> {
        let rest = text.trim().strip_prefix(PREFIX)?;
        Some(parse(rest))
    }
}

fn parse(rest: &str) -> Result<KeyAddress> {
    let said = "a `y1:` address is `y1:<key>@<relay>`, as `yori pair --anywhere` and `yori invite --anywhere` show it";
    let (key, relay) = rest.split_once(AT).context(said)?;
    let key = PublicKey::parse(key).context(said)?;
    let relay = RelayAddress::parse(relay)?;
    Ok(KeyAddress { key, relay })
}

impl std::fmt::Display for KeyAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{PREFIX}{}{AT}{}", self.key, self.relay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::DeviceKey;

    #[test]
    fn a_y1_address_is_a_key_at_a_relay_and_reads_back() {
        let key = DeviceKey::generate().unwrap().public();
        let pin = format!("sha256:{}", "0f".repeat(32));
        for relay in ["relay.example.org", "relay.example.org:8443", &format!("203.0.113.7:8443#{pin}")] {
            let address = KeyAddress { key, relay: RelayAddress::parse(relay).unwrap() };
            let text = address.to_string();
            assert_eq!(text, format!("y1:{key}@{relay}"));
            assert_eq!(KeyAddress::read(&format!(" {text}\n")).unwrap().unwrap(), address);
        }
    }

    #[test]
    fn only_what_starts_as_one_is_read_as_one_and_a_bad_one_says_how_it_is_written() {
        for other in ["studio", "203.0.113.7:4710", "[::1]:4710", "y2:abc@relay.example.org", ""] {
            assert!(KeyAddress::read(other).is_none(), "{other:?}");
        }
        let key = DeviceKey::generate().unwrap().public();
        for bad in ["y1:".to_string(), format!("y1:{key}"), format!("y1:{key}@"), "y1:short@relay.example.org".into()] {
            let refused = KeyAddress::read(&bad).unwrap().unwrap_err();
            assert!(format!("{refused:#}").contains("relay"), "{bad}: {refused:#}");
        }
    }
}
