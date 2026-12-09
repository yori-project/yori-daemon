//! Each package of the last release compared with the same package now:
//! nothing removed, renumbered or retyped within a major.

use std::collections::BTreeSet;

use prost_reflect::{DescriptorPool, EnumDescriptor, FieldDescriptor, MessageDescriptor};
use prost_types::field_descriptor_proto::{Label, Type};

use super::option_changes::{BothOptions, enum_options_changed, message_options_changed};
use super::options::YoriOptions;
use super::package::Package;
use super::reserved::{enum_reserved_kept, field_reuses_reserved, message_reserved_kept, value_reuses_reserved};
use super::schemas;
use crate::breach::{Breach, Rule};

/// Every change from `released` to `current` that isn't an addition
/// within a major. A package of a new major is compared with nothing; one
/// gone from `current` is refused unless the last release already had a
/// later major of its protocol, which makes this the release after it.
pub(super) fn compare(released: &DescriptorPool, current: &DescriptorPool) -> Vec<Breach> {
    let released_packages = package_names(released);
    let current_packages = package_names(current);
    let options = BothOptions { released: YoriOptions::of(released), current: YoriOptions::of(current) };
    let mut breaches = Vec::new();
    for name in &released_packages {
        if current_packages.contains(name) {
            breaches.extend(compare_package(released, current, &options, name));
        } else if !has_later_major(name, &released_packages) {
            let found = "removed before the release after its protocol's next major";
            breaches.push(Breach::new(Rule::MajorRemoved, name.as_str(), found));
        }
    }
    breaches
}

fn package_names(pool: &DescriptorPool) -> BTreeSet<String> {
    schemas(pool).map(|file| file.package_name().to_string()).collect()
}

fn has_later_major(name: &str, packages: &BTreeSet<String>) -> bool {
    let Some(package) = Package::parse(name) else { return false };
    packages
        .iter()
        .filter_map(|other| Package::parse(other))
        .any(|other| other.protocol == package.protocol && other.major > package.major)
}

fn compare_package(
    released: &DescriptorPool,
    current: &DescriptorPool,
    options: &BothOptions,
    package: &str,
) -> Vec<Breach> {
    let mut breaches = Vec::new();
    for old in released.all_messages().filter(|message| message.package_name() == package) {
        match current.get_message_by_name(old.full_name()) {
            Some(new) => {
                breaches.extend(compare_message(&old, &new));
                breaches.extend(message_reserved_kept(&old, &new));
                breaches.extend(message_options_changed(options, &old, &new));
            }
            None => breaches.push(Breach::new(Rule::MessageRemoved, old.full_name(), "removed")),
        }
    }
    for old in released.all_enums().filter(|enumeration| enumeration.package_name() == package) {
        match current.get_enum_by_name(old.full_name()) {
            Some(new) => {
                breaches.extend(compare_enum(&old, &new));
                breaches.extend(enum_reserved_kept(&old, &new));
                breaches.extend(enum_options_changed(options, &old, &new));
            }
            None => breaches.push(Breach::new(Rule::EnumRemoved, old.full_name(), "removed")),
        }
    }
    breaches
}

fn compare_message(old: &MessageDescriptor, new: &MessageDescriptor) -> Vec<Breach> {
    let mut breaches = Vec::new();
    for old_field in old.fields() {
        match new.get_field_by_name(old_field.name()) {
            Some(new_field) => breaches.extend(compare_field(&old_field, &new_field)),
            None => {
                let found = format!("field {} removed: mark it deprecated instead", old_field.number());
                breaches.push(Breach::new(Rule::FieldRemoved, old_field.full_name(), found));
            }
        }
    }
    let added = new.fields().filter(|field| old.get_field_by_name(field.name()).is_none());
    breaches.extend(added.filter_map(|field| field_reuses_reserved(old, &field)));
    for oneof in old.oneofs().filter(|oneof| !oneof.is_synthetic()) {
        if !new.oneofs().any(|other| other.name() == oneof.name() && !other.is_synthetic()) {
            breaches.push(Breach::new(Rule::OneofRemoved, oneof.full_name(), "removed"));
        }
    }
    breaches
}

/// One breach naming every way the field changed, or none.
fn compare_field(old: &FieldDescriptor, new: &FieldDescriptor) -> Option<Breach> {
    let aspects = [
        ("number", old.number().to_string(), new.number().to_string()),
        ("type", type_of(old), type_of(new)),
        ("label", label_of(old).to_string(), label_of(new).to_string()),
        ("oneof", oneof_of(old), oneof_of(new)),
    ];
    let changed: Vec<String> = aspects
        .into_iter()
        .filter(|(_, was, now)| was != now)
        .map(|(aspect, was, now)| format!("{aspect} {was} → {now}"))
        .collect();
    if changed.is_empty() {
        return None;
    }
    Some(Breach::new(Rule::FieldChanged, old.full_name(), changed.join(", ")))
}

/// A field's type as a schema says it: a message's or enum's full name,
/// or the scalar's own name. Compared by name, as two pools' descriptors
/// never compare equal.
fn type_of(field: &FieldDescriptor) -> String {
    let proto = field.field_descriptor_proto();
    match proto.r#type() {
        Type::Message | Type::Enum | Type::Group => proto.type_name().trim_start_matches('.').to_string(),
        scalar => scalar.as_str_name().trim_start_matches("TYPE_").to_lowercase(),
    }
}

fn label_of(field: &FieldDescriptor) -> &'static str {
    let proto = field.field_descriptor_proto();
    match proto.label() {
        Label::Repeated => "repeated",
        Label::Required => "required",
        Label::Optional if proto.proto3_optional() => "optional",
        Label::Optional => "singular",
    }
}

/// The `oneof` a field is a case of, or "none"; proto3's `optional` is a
/// `oneof` only in the descriptors, so it counts as none.
fn oneof_of(field: &FieldDescriptor) -> String {
    match field.containing_oneof().filter(|oneof| !oneof.is_synthetic()) {
        Some(oneof) => oneof.name().to_string(),
        None => "none".to_string(),
    }
}

fn compare_enum(old: &EnumDescriptor, new: &EnumDescriptor) -> Vec<Breach> {
    let mut breaches = Vec::new();
    for value in old.values() {
        match new.get_value_by_name(value.name()) {
            Some(now) if now.number() == value.number() => {}
            Some(now) => {
                let found = format!("number {} → {}", value.number(), now.number());
                breaches.push(Breach::new(Rule::EnumValueRenumbered, value.full_name(), found));
            }
            None => breaches.push(Breach::new(Rule::EnumValueRemoved, value.full_name(), "removed")),
        }
    }
    let added = new.values().filter(|value| old.get_value_by_name(value.name()).is_none());
    breaches.extend(added.filter_map(|value| value_reuses_reserved(old, &value)));
    breaches
}
