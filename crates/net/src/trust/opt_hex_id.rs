//! An optional [`super::hex_id`].

use serde::{Deserialize, Deserializer, Serializer};

pub fn serialize<S: Serializer>(id: &Option<u64>, s: S) -> Result<S::Ok, S::Error> {
    match id {
        Some(id) => s.serialize_some(&format!("{id:016x}")),
        None => s.serialize_none(),
    }
}

pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    match Option::<String>::deserialize(d)? {
        None => Ok(None),
        Some(text) => {
            super::hex_id::parse(&text).map(Some).ok_or_else(|| serde::de::Error::custom("an id is 16 hex digits"))
        }
    }
}
