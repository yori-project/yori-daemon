//! The items a body read had that this release can't understand, which a
//! kind lists as not understood rather than dropping them.

use prost_reflect::{FieldDescriptor, Kind, MessageDescriptor};

use super::keys::ItemKey;
use super::read::{ItemContent, ReadMessage};

/// An item this release read and can't understand, kept whole: the list
/// or map it is in, its key there, and the keys of the items it is inside,
/// outermost first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotUnderstood {
    pub list: String,
    pub key: ItemKey,
    pub inside: Vec<ItemKey>,
}

/// Every item of `read`, a `message` read, that this release can't
/// understand, at any depth.
pub(super) fn not_understood(message: &MessageDescriptor, read: &ReadMessage) -> Vec<NotUnderstood> {
    let mut found = Vec::new();
    collect(message, read, &mut Vec::new(), &mut found);
    found
}

fn collect(message: &MessageDescriptor, read: &ReadMessage, inside: &mut Vec<ItemKey>, found: &mut Vec<NotUnderstood>) {
    for (number, singular) in &read.singular {
        if let Some(held) = message.get_field(*number).and_then(|field| held_message(&field)) {
            collect(&held, singular, inside, found);
        }
    }
    for (number, items) in &read.items {
        let Some(field) = message.get_field(*number) else { continue };
        let held = held_message(&field);
        for item in items {
            match (&item.content, &held) {
                (ItemContent::NotUnderstood, _) => found.push(NotUnderstood {
                    list: field.full_name().to_string(),
                    key: item.key.clone(),
                    inside: inside.clone(),
                }),
                (ItemContent::Message(read), Some(held)) => {
                    inside.push(item.key.clone());
                    collect(held, read, inside, found);
                    inside.pop();
                }
                _ => {}
            }
        }
    }
}

/// The message a field holds: itself, each of its items, or each of its
/// map's values; none when they aren't messages.
fn held_message(field: &FieldDescriptor) -> Option<MessageDescriptor> {
    let Kind::Message(inner) = field.kind() else { return None };
    if !field.is_map() {
        return Some(inner);
    }
    match inner.map_entry_value_field().kind() {
        Kind::Message(value) => Some(value),
        _ => None,
    }
}
