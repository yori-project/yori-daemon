//! The daemon's file bodies as its schemas (`proto/`) describe them: the
//! one place each kind of file the daemon keeps gets its keeping helper
//! from, and the checks every kind makes as it turns a generated value
//! into its own.

use anyhow::{Context as _, Result};
use prost::{Message, Name};
use yori_proto::keeping::FileBody;

/// The schemas of the daemon's files, generated beside their code.
const DESCRIPTORS: &[u8] = include_bytes!("wire/descriptors.binpb");

/// The body of a kind of file, for a release that knows no feature of it.
pub(crate) fn file_body<W: Message + Name + Default>() -> FileBody<W> {
    FileBody::new(DESCRIPTORS, &[]).unwrap_or_else(|e| panic!("the schema of {}: {e:#}", W::full_name()))
}

/// The value a checked conversion reads from a field that must be there,
/// naming it when it isn't.
pub(crate) fn required<T>(value: Option<T>, field: &str) -> Result<T> {
    value.with_context(|| format!("{field} is missing"))
}

/// A number checked into the range of Yori's own type, naming the field
/// when it isn't.
pub(crate) fn in_range<T: TryFrom<u64>>(value: impl Into<u64>, field: &str) -> Result<T> {
    let value = value.into();
    T::try_from(value).map_err(|_| anyhow::anyhow!("{field} is {value}, out of its range"))
}
