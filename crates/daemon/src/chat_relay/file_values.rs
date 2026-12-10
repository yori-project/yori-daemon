//! The values of a chat's file messages, checked as they become the
//! relay's own: a file whose values aren't (a key of the wrong length, a
//! part that must be there and isn't) is damage, said with the field.

use yori_proto::ChatDevice;

/// The bytes `field` holds, which must be exactly `N` long: a key or an id.
pub(super) fn exact<const N: usize>(bytes: Vec<u8>, field: &str) -> Result<[u8; N], String> {
    let length = bytes.len();
    bytes.try_into().map_err(|_| format!("its {field} is {length} bytes, not {N}"))
}

/// The device key `field` holds.
pub(super) fn device(bytes: Vec<u8>, field: &str) -> Result<ChatDevice, String> {
    exact(bytes, field)
}

/// The part `field` holds, which must be there.
pub(super) fn present<T>(value: Option<T>, field: &str) -> Result<T, String> {
    value.ok_or_else(|| format!("it has no {field}"))
}
