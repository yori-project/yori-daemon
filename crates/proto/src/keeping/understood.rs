//! Whether this release can turn an item it read (a keyed list's item, a
//! map's value or a record) into its own type: no enum number and no
//! `oneof` case it doesn't know, and no value of a field marked
//! `(yori.text)` that isn't UTF-8, in the item or any message it holds
//! singly. An item it can't is kept whole, as the bytes it was read as.

use prost_reflect::{DynamicMessage, FieldDescriptor, Kind, ReflectMessage, Value};

use super::schema::Schema;

/// Whether this release understands an item, or a map's value of `kind`.
pub(super) fn is_understood(schema: &Schema, item: &Value, kind: &Kind) -> bool {
    match (item, kind) {
        (Value::Message(message), _) => is_message_understood(schema, message),
        (Value::EnumNumber(number), Kind::Enum(enumeration)) => enumeration.get_value(*number).is_some(),
        _ => true,
    }
}

/// Whether this release understands an item that is a message. The lists
/// and maps of messages inside it are items of their own, so they don't
/// count.
pub(super) fn is_message_understood(schema: &Schema, message: &DynamicMessage) -> bool {
    !has_unknown_case(message) && message.fields().all(|(field, value)| is_field_understood(schema, &field, value))
}

/// A `oneof` has its message to itself (the schema check holds it), so an
/// unset one beside fields this release doesn't know is a case it doesn't
/// know.
fn has_unknown_case(message: &DynamicMessage) -> bool {
    if message.unknown_fields().next().is_none() {
        return false;
    }
    let descriptor = message.descriptor();
    let mut oneofs = descriptor.oneofs().filter(|oneof| !oneof.is_synthetic());
    oneofs.any(|oneof| oneof.fields().all(|case| !message.has_field(&case)))
}

fn is_field_understood(schema: &Schema, field: &FieldDescriptor, value: &Value) -> bool {
    let kind = field.kind();
    match (value, &kind) {
        (Value::Bytes(bytes), _) if schema.is_utf8_field(field) => is_utf8(bytes),
        (Value::List(items), Kind::Bytes) if schema.is_utf8_field(field) => {
            items.iter().all(|item| item.as_bytes().is_some_and(|bytes| is_utf8(bytes)))
        }
        (Value::List(items), Kind::Enum(_)) => items.iter().all(|item| is_understood(schema, item, &kind)),
        (Value::List(_) | Value::Map(_), _) => true,
        _ => is_understood(schema, value, &kind),
    }
}

fn is_utf8(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok()
}
