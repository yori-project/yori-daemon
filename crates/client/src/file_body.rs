//! The client's file bodies as its schemas (`proto/`) describe them: the
//! one place each kind of file the chat folder holds gets its keeping
//! helper from, and the checks every kind makes as it turns a generated
//! value into its own.

use prost::{Message, Name};
use yori_proto::keeping::FileBody;

/// The schemas of the client's files, generated beside their code.
const DESCRIPTORS: &[u8] = include_bytes!("wire/descriptors.binpb");

/// Every kind of file the client's schemas declare, by its top message's
/// `(yori.file)`: what a hand-over's successor must say it reads of, the
/// client's kinds being said from the same schemas.
pub fn declared_file_kinds() -> Vec<String> {
    yori_proto::keeping::declared_file_kinds(DESCRIPTORS).expect("the client's own schemas read")
}

/// The body of a kind of file, for a release that knows no feature of it.
pub(crate) fn file_body<W: Message + Name + Default>() -> FileBody<W> {
    FileBody::new(DESCRIPTORS, &[]).unwrap_or_else(|e| panic!("the schema of {}: {e:#}", W::full_name()))
}

/// The value a checked conversion reads from a field that must be there,
/// naming it when it isn't.
pub(crate) fn required<T>(value: Option<T>, field: &str) -> Result<T, String> {
    value.ok_or_else(|| format!("{field} is missing"))
}

/// Bytes of a fixed length (a key, an id), naming the field when they
/// aren't that long.
pub(crate) fn fixed<const N: usize>(bytes: Vec<u8>, field: &str) -> Result<[u8; N], String> {
    let length = bytes.len();
    bytes.try_into().map_err(|_| format!("{field} is {length} bytes, not {N}"))
}
