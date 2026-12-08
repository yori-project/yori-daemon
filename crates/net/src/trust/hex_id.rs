//! A 64-bit id as 16 hex digits, as addresses show them (without the `#`).

use serde::{Deserialize, Deserializer, Serializer};

pub fn serialize<S: Serializer>(id: &u64, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&format!("{id:016x}"))
}

pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    let text = String::deserialize(d)?;
    parse(&text).ok_or_else(|| serde::de::Error::custom("an id is 16 hex digits"))
}

pub fn parse(text: &str) -> Option<u64> {
    (text.len() == 16 && text.chars().all(|c| c.is_ascii_hexdigit())).then(|| u64::from_str_radix(text, 16).ok())?
}
