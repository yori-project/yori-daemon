//! A rewrite: the value this release writes, with what it read and doesn't
//! understand carried in, as the bytes it read. Fields it doesn't know go
//! after its own, recursively; a list's items and a map's values are
//! matched by their key (an item removed is gone with what it had, a new
//! one has nothing); an item kept whole goes back after the item it
//! followed when read, or the nearest earlier one still there, else first,
//! unless this release wrote its own item at its key: a key names one
//! fact, so the newest wins, and the one kept whole is replaced, reported.

use std::collections::{BTreeMap, HashSet};

use prost::Message;
use prost_reflect::bytes::Bytes;
use prost_reflect::{DynamicMessage, FieldDescriptor, Kind, MessageDescriptor};

use super::keys::ItemKey;
use super::not_understood::NotUnderstood;
use super::not_written::NotWritten;
use super::read::{ItemContent, ReadItem, ReadMessage, entry_parts};
use super::schema::Schema;
use super::wire::{RawField, delimited, raw_fields};

/// `written`, an encoding of `message` by this release, with what `read`
/// had that it doesn't understand carried in, and the items kept whole
/// that an item it wrote replaced.
pub(super) fn write(
    schema: &Schema,
    message: &MessageDescriptor,
    read: &ReadMessage,
    written: &[u8],
) -> Result<(Vec<u8>, Vec<NotUnderstood>), NotWritten> {
    let mut writer = Writer { schema, inside: Vec::new(), replaced: Vec::new() };
    let bytes = writer.message(message, read, written)?;
    Ok((bytes, writer.replaced))
}

/// A rewrite under way: the keys of the items it is inside, outermost
/// first, and the items kept whole it replaced so far.
struct Writer<'a> {
    schema: &'a Schema,
    inside: Vec<ItemKey>,
    replaced: Vec<NotUnderstood>,
}

impl Writer<'_> {
    fn message(
        &mut self,
        message: &MessageDescriptor,
        read: &ReadMessage,
        written: &[u8],
    ) -> Result<Vec<u8>, NotWritten> {
        let mut fields: BTreeMap<u32, Vec<RawField>> = BTreeMap::new();
        for raw in raw_fields(written).expect("this release's own encoding reads") {
            fields.entry(raw.number).or_default().push(raw);
        }
        for (number, items) in &read.items {
            if items.iter().any(|item| matches!(item.content, ItemContent::NotUnderstood)) {
                fields.entry(*number).or_default();
            }
        }
        let mut out = Vec::new();
        for (number, raws) in fields {
            let field = message.get_field(number).expect("every field written or kept is the message's");
            match field.kind() {
                Kind::Message(inner) if field.is_list() || field.is_map() => {
                    let read_items = read.items.get(&number).map(Vec::as_slice).unwrap_or_default();
                    out.extend(self.items(&field, &inner, read_items, &raws)?);
                }
                Kind::Message(inner) => {
                    for raw in raws {
                        out.extend(self.singular(&field, &inner, read.singular.get(&number), &raw)?);
                    }
                }
                _ => raws.iter().for_each(|raw| out.extend_from_slice(raw.span)),
            }
        }
        read.unknown.iter().for_each(|unknown| out.extend_from_slice(unknown));
        Ok(out)
    }

    fn singular(
        &mut self,
        field: &FieldDescriptor,
        inner: &MessageDescriptor,
        read: Option<&ReadMessage>,
        raw: &RawField,
    ) -> Result<Vec<u8>, NotWritten> {
        let (Some(read), Some(contents)) = (read, raw.contents) else { return Ok(raw.span.to_vec()) };
        Ok(delimited(field.number(), &self.message(inner, read, contents)?))
    }

    /// A list's items or a map's values: those written, each carrying what
    /// the item read with its key had, and those kept whole in their
    /// places, but for any an item written replaces.
    fn items(
        &mut self,
        field: &FieldDescriptor,
        inner: &MessageDescriptor,
        read: &[ReadItem],
        raws: &[RawField],
    ) -> Result<Vec<u8>, NotWritten> {
        let kept: HashSet<&ItemKey> = read
            .iter()
            .filter(|item| matches!(item.content, ItemContent::NotUnderstood))
            .map(|item| &item.key)
            .collect();
        let list = field.full_name().to_string();
        let mut placed: Vec<(ItemKey, Vec<u8>)> = Vec::new();
        for raw in raws {
            let (key, bytes) = self.item(field, inner, read, raw)?;
            if placed.iter().any(|(other, _)| *other == key) {
                return Err(NotWritten::SameKey { list, key });
            }
            if kept.contains(&key) {
                self.replaced.push(NotUnderstood { list: list.clone(), key: key.clone(), inside: self.inside.clone() });
            }
            placed.push((key, bytes));
        }
        place_kept(read, &mut placed);
        Ok(placed.into_iter().flat_map(|(_, bytes)| bytes).collect())
    }

    /// One item written, with its key: carrying what the item read with
    /// that key had, when this release understood it.
    fn item(
        &mut self,
        field: &FieldDescriptor,
        inner: &MessageDescriptor,
        read: &[ReadItem],
        raw: &RawField,
    ) -> Result<(ItemKey, Vec<u8>), NotWritten> {
        let contents = Bytes::copy_from_slice(raw.contents.expect("an item written is a message"));
        let dynamic =
            DynamicMessage::decode(inner.clone(), contents.clone()).expect("this release's own encoding reads");
        let key_field =
            if field.is_map() { inner.map_entry_key_field() } else { self.schema.key_field(inner).expect("keyed") };
        let key = ItemKey::of(&dynamic.get_field(&key_field)).expect("a key is an integer, string or bytes");
        let matched = read.iter().find(|item| item.key == key).and_then(|item| match &item.content {
            ItemContent::Message(read) => Some(read),
            _ => None,
        });
        let Some(matched) = matched else { return Ok((key, raw.span.to_vec())) };
        self.inside.push(key.clone());
        let carried = if field.is_map() {
            self.entry(inner, matched, &contents)
        } else {
            self.message(inner, matched, &contents)
        };
        self.inside.pop();
        Ok((key, delimited(field.number(), &carried?)))
    }

    /// A map's entry, its message value carrying what the value read had.
    fn entry(
        &mut self,
        entry: &MessageDescriptor,
        read: &ReadMessage,
        contents: &Bytes,
    ) -> Result<Vec<u8>, NotWritten> {
        let value_field = entry.map_entry_value_field();
        let Kind::Message(value) = value_field.kind() else { return Ok(contents.to_vec()) };
        let (mut entry_bytes, value_bytes) = entry_parts(contents).expect("this release's own encoding reads");
        entry_bytes.extend(delimited(value_field.number(), &self.message(&value, read, &value_bytes)?));
        Ok(entry_bytes)
    }
}

/// Each item kept whole, after the item it followed when read, or the
/// nearest earlier one still there, else first; none whose key an item
/// written holds now.
fn place_kept(read: &[ReadItem], placed: &mut Vec<(ItemKey, Vec<u8>)>) {
    for (index, item) in read.iter().enumerate() {
        let replaced = placed.iter().any(|(key, _)| *key == item.key);
        if !matches!(item.content, ItemContent::NotUnderstood) || replaced {
            continue;
        }
        let mut earlier = read[..index].iter().rev();
        let after = earlier.find_map(|earlier| placed.iter().position(|(key, _)| *key == earlier.key));
        placed.insert(after.map_or(0, |at| at + 1), (item.key.clone(), item.span.to_vec()));
    }
}

/// `value` encoded, without field `left_out`.
pub(super) fn encode_without(value: &impl Message, left_out: u32) -> Vec<u8> {
    let encoded = value.encode_to_vec();
    let fields = raw_fields(&encoded).expect("this release's own encoding reads");
    fields.iter().filter(|raw| raw.number != left_out).flat_map(|raw| raw.span.iter().copied()).collect()
}
