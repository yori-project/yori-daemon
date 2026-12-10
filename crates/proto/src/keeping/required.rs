//! The features a body or a record requires, worked out from what is
//! written: every feature marked on a `oneof` case or an enum value it
//! holds, kept parts included, so no kind of file works them out by hand.

use std::collections::BTreeSet;

use prost_reflect::{DynamicMessage, Kind, Value};

use super::schema::Schema;

/// Every feature `(yori.requires)` marks on a case `message` holds, or
/// `(yori.value_requires)` on an enum value it holds, at any depth.
pub(super) fn required_features(schema: &Schema, message: &DynamicMessage) -> BTreeSet<String> {
    let mut features = BTreeSet::new();
    collect(schema, message, &mut features);
    features
}

fn collect(schema: &Schema, message: &DynamicMessage, features: &mut BTreeSet<String>) {
    for (field, value) in message.fields() {
        if field.containing_oneof().is_some_and(|oneof| !oneof.is_synthetic()) {
            features.extend(schema.requires(&field).filter(|feature| !feature.is_empty()));
        }
        collect_value(schema, &field.kind(), value, features);
    }
}

fn collect_value(schema: &Schema, kind: &Kind, value: &Value, features: &mut BTreeSet<String>) {
    match (value, kind) {
        (Value::Message(message), _) => collect(schema, message, features),
        (Value::EnumNumber(number), Kind::Enum(enumeration)) => {
            let value = enumeration.get_value(*number);
            features
                .extend(value.and_then(|value| schema.value_requires(&value)).filter(|feature| !feature.is_empty()));
        }
        (Value::List(items), _) => items.iter().for_each(|item| collect_value(schema, kind, item, features)),
        (Value::Map(entries), Kind::Message(entry)) => {
            let values = entry.map_entry_value_field().kind();
            entries.values().for_each(|value| collect_value(schema, &values, value, features));
        }
        _ => {}
    }
}
