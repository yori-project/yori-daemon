//! A record: a message written on its own inside its kind's file (a
//! history file's entries, appended one by one), never encoded again once
//! written. One this release can't understand is skipped and its bytes
//! copied as they are, while every other record of the file is read.

use std::collections::BTreeSet;
use std::marker::PhantomData;

use anyhow::Context;
use prost::{Message, Name};
use prost_reflect::bytes::Bytes;
use prost_reflect::{DynamicMessage, MessageDescriptor};

use super::not_read::NotRead;
use super::read::parse;
use super::required::required_features;
use super::schema::Schema;
use super::understood::is_message_understood;

/// A kind of record, `T`.
#[derive(Debug, Clone)]
pub struct FileRecord<T> {
    schema: Schema,
    descriptor: MessageDescriptor,
    record: PhantomData<fn() -> T>,
}

/// A new record, encoded, and the features it requires: its file's
/// `required` must hold them all, so the kind adds any it lacks to the
/// file's header before the record goes in.
#[derive(Debug, Clone, PartialEq)]
pub struct WrittenRecord {
    pub bytes: Vec<u8>,
    pub required: BTreeSet<String>,
}

/// A record read: its value, or, when this release can't understand it,
/// the bytes it was read as, to be copied and never acted on.
#[derive(Debug, Clone, PartialEq)]
pub enum Record<T> {
    Understood(T),
    NotUnderstood(Vec<u8>),
}

impl<T: Message + Name + Default> FileRecord<T> {
    /// `T` as the schemas in `descriptors` describe it. Refused unless it
    /// is marked `(yori.record)` and every list of messages it reaches has
    /// a key.
    pub fn new(descriptors: &[u8]) -> anyhow::Result<FileRecord<T>> {
        let schema = Schema::decode(descriptors)?;
        let name = T::full_name();
        let descriptor = schema.message(&name)?;
        schema.record_kind(&descriptor).with_context(|| format!("{name} isn't marked (yori.record)"))?;
        schema.refuse_unkeyed_lists(&descriptor)?;
        Ok(FileRecord { schema, descriptor, record: PhantomData })
    }

    /// `bytes`, a value of `M`'s field `field` in an item this release
    /// understood, as the UTF-8 text it is. Panics, whatever the value,
    /// when the schema doesn't mark that field `(yori.text)`: only a marked
    /// field's values that aren't UTF-8 are kept whole before they get
    /// here.
    pub fn utf8_of<M: Name>(&self, field: &str, bytes: Vec<u8>) -> String {
        self.schema.utf8_of(&M::full_name(), field, bytes)
    }

    /// A record as `T`, without the items inside it this release can't
    /// understand, or its bytes when it can't understand the record itself.
    pub fn read(&self, record: &[u8]) -> Result<Record<T>, NotRead> {
        let malformed = |why: String| NotRead::Malformed(why);
        let dynamic = DynamicMessage::decode(self.descriptor.clone(), record).map_err(|e| malformed(e.to_string()))?;
        if !is_message_understood(&self.schema, &dynamic) {
            return Ok(Record::NotUnderstood(record.to_vec()));
        }
        let parsed = parse(&self.schema, &self.descriptor, &Bytes::copy_from_slice(record)).map_err(malformed)?;
        T::decode(parsed.understood.as_slice()).map(Record::Understood).map_err(|e| malformed(e.to_string()))
    }

    /// The features a record's bytes require, worked out as a body's are:
    /// every feature this release's schema marks on a case or value it
    /// sets, in a record it can't understand too. A kind joins its
    /// records' for its file's `required` when it writes the file whole.
    pub fn required(&self, record: &[u8]) -> Result<BTreeSet<String>, NotRead> {
        let dynamic = DynamicMessage::decode(self.descriptor.clone(), record)
            .map_err(|error| NotRead::Malformed(error.to_string()))?;
        Ok(required_features(&self.schema, &dynamic))
    }

    /// A new record, written once and never encoded again, with every
    /// feature marked on a case or value it sets.
    pub fn write(&self, value: &T) -> WrittenRecord {
        let bytes = value.encode_to_vec();
        let written =
            DynamicMessage::decode(self.descriptor.clone(), bytes.as_slice()).expect("a record written reads");
        WrittenRecord { required: required_features(&self.schema, &written), bytes }
    }
}
