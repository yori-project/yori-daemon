//! Several values in one golden file: their postcard encodings one after
//! another, which needs no marks between them, as each value's encoding
//! says where it ends.

use serde::Serialize;
use serde::de::DeserializeOwned;

/// `values` encoded one after another.
pub fn encode_in_a_row<T: Serialize>(values: &[T]) -> Vec<u8> {
    values.iter().flat_map(|value| postcard::to_stdvec(value).expect("a sample encodes")).collect()
}

/// The values encoded one after another in `bytes`, to their end.
pub fn decode_in_a_row<T: DeserializeOwned>(mut bytes: &[u8]) -> postcard::Result<Vec<T>> {
    let mut values = Vec::new();
    while !bytes.is_empty() {
        let (value, rest) = postcard::take_from_bytes(bytes)?;
        values.push(value);
        bytes = rest;
    }
    Ok(values)
}
