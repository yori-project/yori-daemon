//! An item's key: its `(yori.key)` field in a list's items, or its key in
//! a map, by which a rewrite matches each item it read to one it writes.

use std::fmt;

use prost_reflect::Value;

/// One item's key: an integer, a string or bytes (or a map's `bool`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ItemKey {
    Signed(i64),
    Unsigned(u64),
    Bool(bool),
    Text(String),
    Bytes(Vec<u8>),
}

impl ItemKey {
    /// The key a field's value is, if it can be one.
    pub(super) fn of(value: &Value) -> Option<ItemKey> {
        Some(match value {
            Value::I32(number) => ItemKey::Signed(i64::from(*number)),
            Value::I64(number) => ItemKey::Signed(*number),
            Value::U32(number) => ItemKey::Unsigned(u64::from(*number)),
            Value::U64(number) => ItemKey::Unsigned(*number),
            Value::Bool(value) => ItemKey::Bool(*value),
            Value::String(text) => ItemKey::Text(text.clone()),
            Value::Bytes(bytes) => ItemKey::Bytes(bytes.to_vec()),
            _ => return None,
        })
    }
}

impl fmt::Display for ItemKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ItemKey::Signed(number) => write!(f, "{number}"),
            ItemKey::Unsigned(number) => write!(f, "{number}"),
            ItemKey::Bool(value) => write!(f, "{value}"),
            ItemKey::Text(text) => write!(f, "{text:?}"),
            ItemKey::Bytes(bytes) => write!(f, "{} bytes", bytes.len()),
        }
    }
}
