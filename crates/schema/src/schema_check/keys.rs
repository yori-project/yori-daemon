//! Where `(yori.key)` may be: on a singular integer, string or bytes field,
//! in no `oneof`, of a message that is a list's items or a map's values,
//! so every rewrite can match an item by it.

use std::collections::HashSet;

use prost_reflect::{DescriptorPool, FieldDescriptor, Kind};

use super::options::YoriOptions;
use crate::breach::{Breach, Rule};

/// Every field marked `(yori.key)` where a key can't be.
pub(super) fn check_keys(pool: &DescriptorPool) -> Vec<Breach> {
    let options = YoriOptions::of(pool);
    let items = items_and_values(pool);
    let mut breaches = Vec::new();
    for message in pool.all_messages() {
        for field in message.fields().filter(|field| options.is_key(field)) {
            let found = if !is_key_type(&field) {
                "a key is a singular integer, string or bytes field"
            } else if field.containing_oneof().is_some() {
                "a key is in no oneof, and isn't optional"
            } else if !items.contains(message.full_name()) {
                "a key is on a message that is a list's items or a map's values"
            } else {
                continue;
            };
            breaches.push(Breach::new(Rule::KeyMisplaced, field.full_name(), found));
        }
    }
    breaches
}

fn is_key_type(field: &FieldDescriptor) -> bool {
    !field.is_list()
        && !field.is_map()
        && matches!(
            field.kind(),
            Kind::Int32
                | Kind::Int64
                | Kind::Uint32
                | Kind::Uint64
                | Kind::Sint32
                | Kind::Sint64
                | Kind::Fixed32
                | Kind::Fixed64
                | Kind::Sfixed32
                | Kind::Sfixed64
                | Kind::String
                | Kind::Bytes
        )
}

/// The full names of the messages some list holds as its items, or some
/// map as its values.
fn items_and_values(pool: &DescriptorPool) -> HashSet<String> {
    let mut held = HashSet::new();
    for field in pool.all_messages().flat_map(|message| message.fields().collect::<Vec<_>>()) {
        let Kind::Message(inner) = field.kind() else { continue };
        if field.is_map() {
            if let Kind::Message(value) = inner.map_entry_value_field().kind() {
                held.insert(value.full_name().to_string());
            }
        } else if field.is_list() {
            held.insert(inner.full_name().to_string());
        }
    }
    held
}
