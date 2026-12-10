//! Where `(yori.text)` may be: on a `bytes` field of a file schema's
//! message inside a keyed list's items, a map's values or a record. A
//! reader keeps an item whose marked value isn't UTF-8 whole, so the mark
//! needs such an item to keep: anywhere else it would mark a value nothing
//! can keep.

use prost_reflect::{DescriptorPool, FieldDescriptor, Kind};

use super::file_types::FileTypes;
use crate::breach::{Breach, Rule};

/// Every field marked `(yori.text)` where the mark can't be.
pub(super) fn check_texts(pool: &DescriptorPool, types: &FileTypes) -> Vec<Breach> {
    let marked = pool.all_messages().flat_map(|message| message.fields().collect::<Vec<_>>());
    marked.filter(|field| types.options().is_utf8_field(field)).filter_map(|field| misplaced(types, &field)).collect()
}

fn misplaced(types: &FileTypes, field: &FieldDescriptor) -> Option<Breach> {
    let message = field.parent_message();
    let found = if field.is_map() || field.kind() != Kind::Bytes {
        "(yori.text) is on a bytes field"
    } else if !types.messages().any(|held| held.full_name() == message.full_name()) {
        "(yori.text) is for file schemas"
    } else if !types.inside_keyed_items(message.full_name()) {
        "(yori.text) is inside a keyed list's items, a map's values or a record"
    } else {
        return None;
    };
    Some(Breach::new(Rule::TextMisplaced, field.full_name(), found))
}
