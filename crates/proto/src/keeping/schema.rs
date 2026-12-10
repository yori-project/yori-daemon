//! The schemas a kind of file is read and written by: their descriptors,
//! and Yori's options in them, looked up by name in one place.

use anyhow::{Context, bail};
use prost_reflect::{
    DescriptorPool, DynamicMessage, EnumValueDescriptor, ExtensionDescriptor, FieldDescriptor, Kind, MessageDescriptor,
};

/// Every kind of file `descriptors`' schemas declare, by its top message's
/// `(yori.file)`, once for each message that says one: what a build's
/// kinds of file are held to, so none is left out of what it says it reads.
pub fn declared_file_kinds(descriptors: &[u8]) -> anyhow::Result<Vec<String>> {
    let schema = Schema::decode(descriptors)?;
    Ok(schema.pool.all_messages().filter_map(|message| schema.file_kind(&message)).collect())
}

/// A crate's file schemas, from the descriptors generated beside its code.
#[derive(Debug, Clone)]
pub(super) struct Schema {
    pool: DescriptorPool,
    file: Option<ExtensionDescriptor>,
    record: Option<ExtensionDescriptor>,
    key: Option<ExtensionDescriptor>,
    requires: Option<ExtensionDescriptor>,
    value_requires: Option<ExtensionDescriptor>,
}

impl Schema {
    /// The schemas of `descriptors`, an encoded `FileDescriptorSet`.
    pub fn decode(descriptors: &[u8]) -> anyhow::Result<Schema> {
        let pool = DescriptorPool::decode(descriptors).context("reading the schemas' descriptors")?;
        let option = |name: &str| pool.get_extension_by_name(name);
        Ok(Schema {
            file: option("yori.file"),
            record: option("yori.record"),
            key: option("yori.key"),
            requires: option("yori.requires"),
            value_requires: option("yori.value_requires"),
            pool,
        })
    }

    /// The message named `name`.
    pub fn message(&self, name: &str) -> anyhow::Result<MessageDescriptor> {
        self.pool.get_message_by_name(name).with_context(|| format!("{name} isn't in the schemas"))
    }

    /// The schema check gives every list of messages in a file schema a
    /// key; one without is a schema this can't keep, refused before
    /// anything is read by it.
    pub fn refuse_unkeyed_lists(&self, message: &MessageDescriptor) -> anyhow::Result<()> {
        self.refuse_unkeyed_lists_below(message, &mut Vec::new())
    }

    /// The kind `(yori.file)` marks a file's top message with.
    pub fn file_kind(&self, message: &MessageDescriptor) -> Option<String> {
        text(&message.options(), self.file.as_ref())
    }

    /// The kind `(yori.record)` marks a record with.
    pub fn record_kind(&self, message: &MessageDescriptor) -> Option<String> {
        text(&message.options(), self.record.as_ref())
    }

    /// The field of a list's items marked `(yori.key)`.
    pub fn key_field(&self, items: &MessageDescriptor) -> Option<FieldDescriptor> {
        let key = self.key.as_ref()?;
        items.fields().find(|field| field.options().get_extension(key).as_bool() == Some(true))
    }

    /// The feature `(yori.requires)` marks a `oneof` case with.
    pub fn requires(&self, field: &FieldDescriptor) -> Option<String> {
        text(&field.options(), self.requires.as_ref())
    }

    /// The feature `(yori.value_requires)` marks an enum value with.
    pub fn value_requires(&self, value: &EnumValueDescriptor) -> Option<String> {
        text(&value.options(), self.value_requires.as_ref())
    }

    /// `seen` holds the messages already looked at, as a schema's messages
    /// may hold each other.
    fn refuse_unkeyed_lists_below(&self, message: &MessageDescriptor, seen: &mut Vec<String>) -> anyhow::Result<()> {
        if seen.iter().any(|name| name == message.full_name()) {
            return Ok(());
        }
        seen.push(message.full_name().to_string());
        for field in message.fields() {
            let Kind::Message(inner) = field.kind() else { continue };
            if field.is_list() && self.key_field(&inner).is_none() {
                bail!("{}'s items have no field marked (yori.key)", field.full_name());
            }
            let held = if field.is_map() { inner.map_entry_value_field().kind() } else { Kind::Message(inner) };
            if let Kind::Message(held) = held {
                self.refuse_unkeyed_lists_below(&held, seen)?;
            }
        }
        Ok(())
    }
}

fn text(options: &DynamicMessage, option: Option<&ExtensionDescriptor>) -> Option<String> {
    let option = option?;
    if !options.has_extension(option) {
        return None;
    }
    options.get_extension(option).as_str().map(str::to_string)
}
