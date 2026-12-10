//! A device key: its fingerprint, its text, what TLS carries for it, the
//! secrets a listener derives from it (the key `device.key` holds).

use super::trust_file::LAPTOP;
use super::{bytes, golden, hex};
use crate::fs::tests::Scratch;
use crate::key::PublicKey;
use crate::key::as_is::{KEY_FILE, SECRET};
use crate::legacy::key::{FINGERPRINT_LABEL, TEXT_ALPHABET, derive, fingerprint, text};
use crate::legacy::quic::{IDS_LABEL, RESET_LABEL};
use crate::legacy::tls::{ED25519_SPKI, spki};
use yori_golden::listed;

const DERIVED_FILE: &str = "key/derived.txt";

#[test]
fn legacy_holds_what_a_key_derives() {
    assert_eq!(String::from_utf8(golden().read(DERIVED_FILE)).expect("text"), derived(), "legacy derives otherwise");
}

#[test]
fn release_agrees_on_what_a_key_derives() {
    let public = PublicKey::parse(LAPTOP).expect("a key");
    let bytes = *public.as_bytes();
    assert_eq!(public.fingerprint(), crate::Fingerprint(fingerprint(&bytes).0), "0.1.1 fingerprints otherwise");
    assert_eq!(crate::fingerprint(&[0; 32]).0, fingerprint(&[0; 32]).0);
    assert_eq!(public.to_string(), text(&bytes), "0.1.1 writes a key otherwise");
    assert_eq!(crate::tls::spki(&public), spki(&bytes), "0.1.1 shows a key to TLS otherwise");
    let home = Scratch::new("legacy-key");
    std::fs::write(crate::key::key_file(&home.0), golden().read(KEY_FILE)).expect("writing device.key");
    let key = crate::key::load(&home.0).expect("0.1.1 reads the key");
    for label in [RESET_LABEL, IDS_LABEL] {
        assert_eq!(*key.derive(label), derive(&SECRET, label), "0.1.1 derives otherwise");
    }
    golden().check(DERIVED_FILE, derived().as_bytes());
}

/// Legacy's constants, and what it derives from the fixed key and
/// secret.
fn derived() -> String {
    let key = *PublicKey::parse(LAPTOP).expect("a key").as_bytes();
    listed(&[
        ("FINGERPRINT_LABEL", bytes(FINGERPRINT_LABEL)),
        ("TEXT_ALPHABET", TEXT_ALPHABET.to_string()),
        ("ED25519_SPKI", hex(&ED25519_SPKI)),
        ("key", hex(&key)),
        ("fingerprint", hex(&fingerprint(&key).0)),
        ("fingerprint of zeros", hex(&fingerprint(&[0; 32]).0)),
        ("text", text(&key)),
        ("spki", hex(&spki(&key))),
        ("secret", hex(&SECRET)),
        ("derived RESET_LABEL", hex(&derive(&SECRET, RESET_LABEL))),
        ("derived IDS_LABEL", hex(&derive(&SECRET, IDS_LABEL))),
    ])
}
