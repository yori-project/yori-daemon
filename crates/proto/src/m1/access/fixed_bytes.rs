//! The device keys this area reads, 32 bytes each, checked in one place
//! ([`exactly`]), so one of another length refuses its message alone,
//! naming the field. (A fingerprint's 8 are checked with every area's.)

use anyhow::{Context as _, Result};

/// `bytes`, the field `name`, which are exactly `N`.
fn exactly<const N: usize>(name: &str, bytes: Vec<u8>) -> Result<[u8; N]> {
    let length = bytes.len();
    bytes.try_into().ok().with_context(|| format!("{name} of {length} bytes, not {N}"))
}

/// A device key, the field `name`.
pub(super) fn key_of(name: &str, bytes: Vec<u8>) -> Result<[u8; 32]> {
    exactly(name, bytes)
}

/// A device key, the field `name`, that may be none.
pub(super) fn maybe_key_of(name: &str, bytes: Option<Vec<u8>>) -> Result<Option<[u8; 32]>> {
    bytes.map(|b| key_of(name, b)).transpose()
}
