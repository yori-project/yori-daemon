//! Key codes, as joining at pairing version 3 derives from them: the text
//! a typed code is hashed as, its verifier, its 16-bit tag (named in a
//! join's `Hello` and announced nearby), the proof a joiner sends, and the
//! salt a machine gives for a tag no live invite has.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]). The words a code is made
//! of are 0.1.1's list, which the golden bytes keep; reading a code's
//! words against a list is the reader's.

use sha2::{Digest as _, Sha256};

/// How many words the list has.
pub const WORD_COUNT: usize = 1024;

/// A verifier's hash starts with this.
pub const HASH_LABEL: &[u8] = b"yori key code\0";

/// A tag's hash starts with this.
pub const TAG_LABEL: &[u8] = b"yori key code tag\0";

/// A proof's hash starts with this.
pub const PROOF_LABEL: &[u8] = b"yori key code proof\0";

/// The label the value a proof is bound to is exported with.
pub const EXPORTER_LABEL: &[u8] = b"EXPORTER-yori-join";

/// A decoy salt's hash starts with this.
pub const DECOY_SALT_LABEL: &[u8] = b"yori decoy salt\0";

/// A typed code as it is hashed: lower case, its parts (between `-` or
/// spaces) joined by `-`.
pub fn canonical(typed: &str) -> String {
    let lower = typed.to_ascii_lowercase();
    let parts: Vec<&str> = lower.split(|c: char| c == '-' || c.is_whitespace()).filter(|p| !p.is_empty()).collect();
    parts.join("-")
}

/// The verifier of the code `canonical` (as [`canonical`] gives it) with
/// the invite's `salt`.
pub fn verifier(canonical: &str, salt: &[u8; 16]) -> [u8; 32] {
    Sha256::new().chain_update(HASH_LABEL).chain_update(salt).chain_update(canonical.as_bytes()).finalize().into()
}

/// The code `canonical`'s tag.
pub fn tag(canonical: &str) -> u16 {
    let digest = Sha256::new().chain_update(TAG_LABEL).chain_update(canonical.as_bytes()).finalize();
    u16::from_be_bytes([digest[0], digest[1]])
}

/// What a joiner sends to prove it knows the code whose verifier is
/// `verifier`, on the TLS session that exported `exported`.
pub fn proof(exported: &[u8; 32], verifier: &[u8; 32]) -> [u8; 32] {
    Sha256::new().chain_update(PROOF_LABEL).chain_update(exported).chain_update(verifier).finalize().into()
}

/// The salt a machine whose decoy secret is `decoys` gives for `tag`.
pub fn decoy_salt(decoys: &[u8; 32], tag: u16) -> [u8; 16] {
    let digest =
        Sha256::new().chain_update(DECOY_SALT_LABEL).chain_update(decoys).chain_update(tag.to_be_bytes()).finalize();
    let mut salt = [0u8; 16];
    salt.copy_from_slice(&digest[..16]);
    salt
}
