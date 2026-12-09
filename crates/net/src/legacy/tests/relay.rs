//! A relay's address as text, and a `y1:` address: the forms pairing's
//! messages, `trust.json` and people carry between machines.

use super::golden;
use super::trust_file::STUDIO;
use crate::legacy::relay::{DEFAULT_PORT, RelayAddress, key_address};
use yori_golden::listed;

const WRITTEN_FILE: &str = "relay/written.txt";

#[test]
fn legacy_holds_how_relays_and_y1_addresses_are_written() {
    assert_eq!(String::from_utf8(golden().read(WRITTEN_FILE)).expect("text"), written(), "legacy writes otherwise");
}

#[test]
fn release_agrees_on_how_relays_and_y1_addresses_are_written() {
    assert_eq!(crate::relay::DEFAULT_PORT, DEFAULT_PORT, "0.1.1 has another default port");
    for relay in relays() {
        let release = crate::relay::RelayAddress::parse(&relay.0).expect("0.1.1 reads it");
        assert_eq!(release.to_string(), relay.0, "0.1.1 writes it otherwise");
        let address = crate::relay::KeyAddress { key: crate::PublicKey::parse(STUDIO).expect("a key"), relay: release };
        assert_eq!(address.to_string(), key_address(STUDIO, &relay), "0.1.1 writes a y1: address otherwise");
        let read = crate::relay::KeyAddress::read(&key_address(STUDIO, &relay)).expect("a y1: address");
        assert_eq!(read.expect("0.1.1 reads it"), address);
    }
    golden().check(WRITTEN_FILE, written().as_bytes());
}

/// A relay by name at the default port (443 itself, not the constant, so
/// a change to the constant shows), one at another, an IPv6 one, and one
/// checked by its pin.
fn relays() -> [RelayAddress; 4] {
    let pin = format!("sha256:{}", "ab".repeat(32));
    [
        RelayAddress::written("relay.example.org", 443, None),
        RelayAddress::written("relay.example.org", 8443, None),
        RelayAddress::written("2001:db8::7", 8443, None),
        RelayAddress::written("203.0.113.7", 8443, Some(&pin)),
    ]
}

/// Each relay, then its `y1:` address.
fn written() -> String {
    let lines: Vec<(&str, String)> =
        relays().iter().flat_map(|relay| [("relay", relay.0.clone()), ("y1", key_address(STUDIO, relay))]).collect();
    listed(&lines)
}
