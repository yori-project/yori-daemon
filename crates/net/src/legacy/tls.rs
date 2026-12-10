//! What TLS carries in place of a certificate: the device key as an
//! Ed25519 SubjectPublicKeyInfo (RFC 7250, RFC 8410).
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

/// The DER of an Ed25519 SubjectPublicKeyInfo, before its 32 key bytes.
pub const ED25519_SPKI: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];

/// `key` as a SubjectPublicKeyInfo.
pub fn spki(key: &[u8; 32]) -> Vec<u8> {
    let mut der = Vec::with_capacity(ED25519_SPKI.len() + key.len());
    der.extend_from_slice(&ED25519_SPKI);
    der.extend_from_slice(key);
    der
}
