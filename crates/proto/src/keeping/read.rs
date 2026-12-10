//! A body as it was read, beside the value this release decodes from it:
//! every field it doesn't know, as the bytes read, and each keyed list's
//! items and each map's values by their key, those it can't understand as
//! the bytes read, so a rewrite writes them back exactly.

use std::collections::{BTreeMap, HashSet};

use prost_reflect::bytes::Bytes;
use prost_reflect::{DynamicMessage, FieldDescriptor, Kind, MessageDescriptor};

use super::keys::ItemKey;
use super::schema::Schema;
use super::understood::{is_message_understood, is_understood};
use super::wire::{delimited, raw_fields};

/// What one message read had that a rewrite carries.
#[derive(Debug, Clone, Default)]
pub(super) struct ReadMessage {
    /// Fields this release doesn't know, as read, in order.
    pub unknown: Vec<Bytes>,
    /// Each message held singly, by its field's number.
    pub singular: BTreeMap<u32, ReadMessage>,
    /// Each keyed list's items and each map's values, by the field's
    /// number, in the order read.
    pub items: BTreeMap<u32, Vec<ReadItem>>,
}

/// A list's item or a map's value, as read.
#[derive(Debug, Clone)]
pub(super) struct ReadItem {
    pub key: ItemKey,
    /// The whole field it was read as.
    pub span: Bytes,
    pub content: ItemContent,
}

#[derive(Debug, Clone)]
pub(super) enum ItemContent {
    /// Kept whole, as `span`, and never changed.
    NotUnderstood,
    Message(ReadMessage),
    /// A map's value that isn't a message.
    Scalar,
}

/// A message read: what a rewrite carries, and its encoding without the
/// items this release can't understand, which its value is decoded from.
pub(super) struct Parsed {
    pub read: ReadMessage,
    pub understood: Vec<u8>,
}

/// Reads `bytes` as `message`. Refused, in words, when it doesn't decode
/// or a list or map holds two items with the same key.
pub(super) fn parse(schema: &Schema, message: &MessageDescriptor, bytes: &Bytes) -> Result<Parsed, String> {
    let mut read = ReadMessage::default();
    let mut understood = Vec::new();
    for raw in raw_fields(bytes)? {
        let span = bytes.slice_ref(raw.span);
        let Some(field) = message.get_field(raw.number) else {
            read.unknown.push(span);
            continue;
        };
        let (Kind::Message(inner), Some(contents)) = (field.kind(), raw.contents) else {
            understood.extend_from_slice(&span);
            continue;
        };
        let contents = bytes.slice_ref(contents);
        let (kept, bytes) = parse_message_field(schema, &field, &inner, contents, span)?;
        match kept {
            Held::Singular(_) if read.singular.contains_key(&raw.number) => {
                return Err(format!("{} is given twice", field.full_name()));
            }
            Held::Singular(singular) => _ = read.singular.insert(raw.number, singular),
            Held::Item(item) => read.items.entry(raw.number).or_default().push(item),
        }
        understood.extend(bytes.into_iter().flatten());
    }
    refuse_same_keys(message, &read)?;
    Ok(Parsed { read, understood })
}

/// A message field read: what it holds, and its encoding without what
/// this release can't understand (none when it is that).
enum Held {
    Singular(ReadMessage),
    Item(ReadItem),
}

fn parse_message_field(
    schema: &Schema,
    field: &FieldDescriptor,
    inner: &MessageDescriptor,
    contents: Bytes,
    span: Bytes,
) -> Result<(Held, Option<Vec<u8>>), String> {
    if field.is_map() {
        return parse_entry(schema, field.number(), inner, contents, span);
    }
    if field.is_list() {
        return parse_item(schema, field, inner, contents, span);
    }
    let parsed = parse(schema, inner, &contents)?;
    Ok((Held::Singular(parsed.read), Some(delimited(field.number(), &parsed.understood))))
}

fn parse_item(
    schema: &Schema,
    field: &FieldDescriptor,
    items: &MessageDescriptor,
    contents: Bytes,
    span: Bytes,
) -> Result<(Held, Option<Vec<u8>>), String> {
    let dynamic = decode(items, &contents)?;
    let key_field = schema.key_field(items).ok_or_else(|| format!("{}'s items have no key", field.full_name()))?;
    let key = ItemKey::of(&dynamic.get_field(&key_field)).ok_or("a key that is no integer, string or bytes")?;
    if !is_message_understood(schema, &dynamic) {
        return Ok((Held::Item(ReadItem { key, span, content: ItemContent::NotUnderstood }), None));
    }
    let parsed = parse(schema, items, &contents)?;
    let understood = delimited(field.number(), &parsed.understood);
    Ok((Held::Item(ReadItem { key, span, content: ItemContent::Message(parsed.read) }), Some(understood)))
}

/// A map's entry: its key (field 1) and its value (field 2).
fn parse_entry(
    schema: &Schema,
    number: u32,
    entry: &MessageDescriptor,
    contents: Bytes,
    span: Bytes,
) -> Result<(Held, Option<Vec<u8>>), String> {
    let dynamic = decode(entry, &contents)?;
    let key = ItemKey::of(&dynamic.get_field(&entry.map_entry_key_field())).ok_or("a map key of no known kind")?;
    let value_field = entry.map_entry_value_field();
    if !is_understood(schema, &dynamic.get_field(&value_field), &value_field.kind()) {
        return Ok((Held::Item(ReadItem { key, span, content: ItemContent::NotUnderstood }), None));
    }
    let Kind::Message(value) = value_field.kind() else {
        return Ok((
            Held::Item(ReadItem { key, span: span.clone(), content: ItemContent::Scalar }),
            Some(span.to_vec()),
        ));
    };
    let (key_bytes, value_bytes) = entry_parts(&contents)?;
    let parsed = parse(schema, &value, &value_bytes)?;
    let mut understood = key_bytes;
    understood.extend(delimited(value_field.number(), &parsed.understood));
    let item = ReadItem { key, span, content: ItemContent::Message(parsed.read) };
    Ok((Held::Item(item), Some(delimited(number, &understood))))
}

/// A map entry's key field, as encoded, and its value's contents (none
/// when the value is empty).
pub(super) fn entry_parts(contents: &Bytes) -> Result<(Vec<u8>, Bytes), String> {
    let mut key = Vec::new();
    let mut value = Bytes::new();
    for raw in raw_fields(contents)? {
        match (raw.number, raw.contents) {
            (1, _) => key.extend_from_slice(raw.span),
            (2, Some(value_contents)) => value = contents.slice_ref(value_contents),
            _ => {}
        }
    }
    Ok((key, value))
}

fn decode(message: &MessageDescriptor, contents: &Bytes) -> Result<DynamicMessage, String> {
    DynamicMessage::decode(message.clone(), contents.clone()).map_err(|error| error.to_string())
}

/// Keys are keys: two items with one key can't be matched to what is
/// written, so such a body is no body of its kind.
fn refuse_same_keys(message: &MessageDescriptor, read: &ReadMessage) -> Result<(), String> {
    for (number, items) in &read.items {
        let mut seen = HashSet::new();
        if let Some(twice) = items.iter().find(|item| !seen.insert(&item.key)) {
            let field = message.get_field(*number).map(|field| field.full_name().to_string()).unwrap_or_default();
            return Err(format!("{field} holds two items with key {}", twice.key));
        }
    }
    Ok(())
}
