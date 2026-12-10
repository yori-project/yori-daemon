//! The daemon's file bodies as its schemas (`proto/`) describe them: the
//! one place each kind of file the daemon keeps gets its keeping helper
//! from, and the checks every kind makes as it turns a generated value
//! into its own.

use crate::log::{Log, log};
use anyhow::{Context as _, Result};
use prost::{Message, Name};
use yori_proto::keeping::{FileBody, FileRecord, NotUnderstood};

/// The schemas of the daemon's files, generated beside their code.
const DESCRIPTORS: &[u8] = include_bytes!("wire/descriptors.binpb");

/// Every kind of file the daemon's schemas declare, by its top message's
/// `(yori.file)`: what a hand-over's successor must say it reads of, the
/// daemon's kinds being said from the same schemas.
pub fn declared_file_kinds() -> Vec<String> {
    yori_proto::keeping::declared_file_kinds(DESCRIPTORS).expect("the daemon's own schemas read")
}

/// The body of a kind of file, for a release that knows no feature of it.
pub(crate) fn file_body<W: Message + Name + Default>() -> FileBody<W> {
    FileBody::new(DESCRIPTORS, &[]).unwrap_or_else(|e| panic!("the schema of {}: {e:#}", W::full_name()))
}

/// The records of a kind of file, each a message after its body.
pub(crate) fn file_record<W: Message + Name + Default>() -> FileRecord<W> {
    FileRecord::new(DESCRIPTORS).unwrap_or_else(|e| panic!("the schema of {}: {e:#}", W::full_name()))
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

/// Say in `log` each item of `what` a write `replaced`: one a later
/// release wrote, kept whole, that an item this release wrote at its key
/// took the place of. Every kind says it so, as it writes, so no
/// replacement is silent.
pub(crate) fn say_replaced(log: &Log, what: &str, replaced: &[NotUnderstood]) {
    for item in replaced {
        let inside: String = item.inside.iter().map(|key| format!("{key}/")).collect();
        log!(
            log,
            "yori: {what}: the item at key {inside}{} in {}, kept whole from a later release, is replaced by this \
             release's own",
            item.key,
            item.list
        );
    }
}

/// `count` items a file holds that a later release wrote, in the words
/// every kind's log line says them in: "1 item …", "2 items …".
pub(crate) fn not_understood_items(count: usize) -> String {
    let items = if count == 1 { "item" } else { "items" };
    format!("{count} {items} a later release wrote, which this release doesn't understand")
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_item_is_said_alone_and_more_as_items() {
        let words = super::not_understood_items;
        assert_eq!(words(1), "1 item a later release wrote, which this release doesn't understand");
        assert_eq!(words(2), "2 items a later release wrote, which this release doesn't understand");
    }
}
