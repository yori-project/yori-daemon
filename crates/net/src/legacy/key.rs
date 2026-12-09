//! A device key as other machines and people see it: its fingerprint, its
//! text (in `y1:` addresses and what `yori key` prints), and the secrets a
//! listener derives from it so a daemon that starts again is felt at once
//! ([`crate::legacy::quic::RESET_LABEL`]).
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use sha2::{Digest as _, Sha256};
use yori_proto::legacy::Fingerprint;

/// What a fingerprint hashes before the key.
pub const FINGERPRINT_LABEL: &[u8] = b"yori device key fingerprint\0";

/// The letters a key's text is written in: RFC 4648's base32 alphabet, in
/// lower case, without padding.
pub const TEXT_ALPHABET: &str = "abcdefghijklmnopqrstuvwxyz234567";

/// The fingerprint of a 32-byte public key: the first 8 bytes of SHA-256
/// over [`FINGERPRINT_LABEL`] and the key.
pub fn fingerprint(key: &[u8; 32]) -> Fingerprint {
    let digest = Sha256::new().chain_update(FINGERPRINT_LABEL).chain_update(key).finalize();
    let mut first = [0u8; 8];
    first.copy_from_slice(&digest[..8]);
    Fingerprint(first)
}

/// A public key's text: 52 characters of [`TEXT_ALPHABET`].
pub fn text(key: &[u8; 32]) -> String {
    let mut spec = data_encoding::Specification::new();
    spec.symbols.push_str(TEXT_ALPHABET);
    spec.encoding().expect("a fixed, valid alphabet").encode(key)
}

/// A secret of `label`'s own made from the key whose secret half is
/// `secret`: HMAC-SHA256 under it, over the label.
pub fn derive(secret: &[u8; 32], label: &[u8]) -> [u8; 32] {
    let tag = ring::hmac::sign(&ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret), label);
    tag.as_ref().try_into().expect("HMAC-SHA256 is 32 bytes")
}
