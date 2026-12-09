//! Whether this release can turn an item it read (a keyed list's item, a
//! map's value or a record) into its own type: no enum number and no
//! `oneof` case it doesn't know, in the item or any message it holds
//! singly. An item it can't is kept whole, as the bytes it was read as.

use prost_reflect::{DynamicMessage, FieldDescriptor, Kind, ReflectMessage, Value};

/// Whether this release understands an item, or a map's value of `kind`.
pub(super) fn is_understood(item: &Value, kind: &Kind) -> bool {
    match (item, kind) {
        (Value::Message(message), _) => is_message_understood(message),
        (Value::EnumNumber(number), Kind::Enum(enumeration)) => enumeration.get_value(*number).is_some(),
        _ => true,
    }
}

/// Whether this release understands an item that is a message. The lists
/// and maps of messages inside it are items of their own, so they don't
/// count.
pub(super) fn is_message_understood(message: &DynamicMessage) -> bool {
    !has_unknown_case(message) && message.fields().all(|(field, value)| is_field_understood(&field, value))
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

fn is_field_understood(field: &FieldDescriptor, value: &Value) -> bool {
    let kind = field.kind();
    match (value, &kind) {
        (Value::List(items), Kind::Enum(_)) => items.iter().all(|item| is_understood(item, &kind)),
        (Value::List(_) | Value::Map(_), _) => true,
        _ => is_understood(value, &kind),
    }
}
