//! Wire values checked as they become Yori's own: a number into its range,
//! a fingerprint's length, a field the domain requires. Each failure names
//! what was wrong, and refuses that message alone.

use crate::Fingerprint;
use anyhow::{Context as _, Result};

/// `value`, the field `name`, as a `u16`.
pub(super) fn u16_of(name: &str, value: u32) -> Result<u16> {
    u16::try_from(value).ok().with_context(|| format!("{name} {value} is past {}", u16::MAX))
}

/// `value`, the field `name`, as a `u8`.
pub(super) fn u8_of(name: &str, value: u32) -> Result<u8> {
    u8::try_from(value).ok().with_context(|| format!("{name} {value} is past {}", u8::MAX))
}

/// `value`, the field `name`, as a `usize`.
pub(super) fn usize_of(name: &str, value: u64) -> Result<usize> {
    usize::try_from(value).ok().with_context(|| format!("{name} {value} is past {}", usize::MAX))
}

/// `value`, the field `name`, which the domain requires: missing refuses
/// the message, naming it.
pub(super) fn required<T>(name: &str, value: Option<T>) -> Result<T> {
    value.with_context(|| format!("{name} is missing"))
}

/// A fingerprint's bytes, which are exactly 8.
pub(super) fn fingerprint_of(bytes: Option<Vec<u8>>) -> Result<Option<Fingerprint>> {
    let Some(bytes) = bytes else { return Ok(None) };
    let length = bytes.len();
    let bytes: [u8; 8] = bytes.try_into().ok().with_context(|| format!("a fingerprint of {length} bytes, not 8"))?;
    Ok(Some(Fingerprint(bytes)))
}

/// A fingerprint as its bytes.
pub(super) fn fingerprint_bytes(fingerprint: &Option<Fingerprint>) -> Option<Vec<u8>> {
    fingerprint.as_ref().map(|f| f.0.to_vec())
}

/// `bytes`, the field `name`, which are exactly `N` (a device key's 32, a
/// chat's `next` 16).
pub(super) fn array_of<const N: usize>(name: &str, bytes: Vec<u8>) -> Result<[u8; N]> {
    let length = bytes.len();
    bytes.try_into().ok().with_context(|| format!("{name} of {length} bytes, not {N}"))
}
