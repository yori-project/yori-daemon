//! The rules for file schemas, whose rewrites keep what a release doesn't
//! understand: each file's top message says what a reader must know,
//! every list of messages can be matched item by item, and a `oneof` or an
//! enum grows only where an older release never changes it.

use prost_reflect::{DescriptorPool, EnumDescriptor, Kind, MessageDescriptor};

use super::file_types::FileTypes;
use super::options::names_feature;
use super::{records, texts, top_messages};
use crate::breach::{Breach, Rule};

/// Every breach of a file's top message or a record, every `(yori.text)`
/// out of place, every `oneof` sharing
/// its message, every list of messages in a file
/// schema whose items haven't exactly one key, and every `oneof` case or
/// enum value added since `released` to a `oneof` or enum it had that is
/// neither inside a keyed list's items nor behind a required feature.
pub(super) fn check_file_rules(released: &DescriptorPool, current: &DescriptorPool) -> Vec<Breach> {
    let types = FileTypes::of(current);
    let mut breaches = top_messages::check_top_messages(current, &types);
    breaches.extend(records::check_records(current, &types));
    breaches.extend(texts::check_texts(current, &types));
    breaches.extend(lists_without_key(&types));
    breaches.extend(types.messages().filter_map(oneof_not_alone));
    for message in types.messages() {
        if let Some(old) = released.get_message_by_name(message.full_name()) {
            breaches.extend(grown_oneofs(&types, &old, message));
        }
    }
    for enumeration in types.enums() {
        if let Some(old) = released.get_enum_by_name(enumeration.full_name()) {
            breaches.extend(grown_enum(&types, &old, enumeration));
        }
    }
    breaches
}

fn lists_without_key(types: &FileTypes) -> Vec<Breach> {
    let mut breaches = Vec::new();
    for message in types.messages() {
        for field in message.fields().filter(|field| field.is_list()) {
            let Kind::Message(items) = field.kind() else { continue };
            let keys = types.key_fields(&items);
            if keys != 1 {
                let found = format!("its items, {}, have {keys} fields marked (yori.key), not one", items.full_name());
                breaches.push(Breach::new(Rule::ListWithoutKey, field.full_name(), found));
            }
        }
    }
    breaches
}

/// A `oneof` has its message to itself, so an unknown field beside one
/// that arrived unset is always a case the reader doesn't know.
fn oneof_not_alone(message: &MessageDescriptor) -> Option<Breach> {
    let mut oneofs = message.oneofs().filter(|oneof| !oneof.is_synthetic());
    let oneof = oneofs.next()?;
    let beside = message.fields().filter(|field| field.containing_oneof().is_none_or(|of| of.name() != oneof.name()));
    let beside: Vec<String> = beside.map(|field| field.name().to_string()).collect();
    if beside.is_empty() {
        return None;
    }
    let found =
        format!("oneof {} has {} beside it: a oneof has its message to itself", oneof.name(), beside.join(", "));
    Some(Breach::new(Rule::OneofNotAlone, message.full_name(), found))
}

fn grown_oneofs(types: &FileTypes, old: &MessageDescriptor, new: &MessageDescriptor) -> Vec<Breach> {
    if types.inside_keyed_items(new.full_name()) {
        return Vec::new();
    }
    let old_oneofs: Vec<String> =
        old.oneofs().filter(|oneof| !oneof.is_synthetic()).map(|oneof| oneof.name().to_string()).collect();
    let grown = new.oneofs().filter(|oneof| old_oneofs.iter().any(|name| name == oneof.name()));
    let added = grown.flat_map(|oneof| oneof.fields().collect::<Vec<_>>());
    added
        .filter(|case| old.get_field_by_name(case.name()).is_none())
        .filter(|case| !names_feature(types.options().requires(case)))
        .map(|case| {
            let found = format!(
                "a case added to {}: outside a keyed list's items, so mark it (yori.requires)",
                new.full_name()
            );
            Breach::new(Rule::GrowthOutsideKeyedItems, case.full_name(), found)
        })
        .collect()
}

fn grown_enum(types: &FileTypes, old: &EnumDescriptor, new: &EnumDescriptor) -> Vec<Breach> {
    if types.enum_inside_keyed_items(new.full_name()) {
        return Vec::new();
    }
    new.values()
        .filter(|value| old.get_value_by_name(value.name()).is_none())
        .filter(|value| !names_feature(types.options().value_requires(value)))
        .map(|value| {
            let found = "a value added: outside a keyed list's items, so mark it (yori.value_requires)";
            Breach::new(Rule::GrowthOutsideKeyedItems, value.full_name(), found)
        })
        .collect()
}
