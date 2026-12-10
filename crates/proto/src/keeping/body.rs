//! A binary file's body: its kind's top message, read as the value this
//! release works with and as what a rewrite carries, and written, `required`
//! and all, only through here.

use std::collections::BTreeSet;
use std::marker::PhantomData;
use std::ops::RangeInclusive;
use std::sync::Arc;

use anyhow::{Context, bail};
use prost::{Message, Name};
use prost_reflect::bytes::Bytes;
use prost_reflect::{DynamicMessage, Kind, MessageDescriptor};

use super::file_kind::{FileKind, Lies};
use super::keys::ItemKey;
use super::not_read::{NeedsFeatures, NotRead};
use super::not_understood::{NotUnderstood, not_understood};
use super::not_written::NotWritten;
use super::read::{ItemContent, ReadMessage, parse};
use super::required::required_features;
use super::schema::Schema;
use super::wire::{delimited, raw_fields};
use super::write::{encode_without, write};

/// Field 1 of every file's top message: the features a reader must know.
const REQUIRED_FIELD: u32 = 1;

/// A body written again: its bytes, and each item kept whole that an item
/// this release wrote at its key replaced (a key names one fact, so the
/// newest wins), for the kind to say rather than drop it silently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rewritten {
    pub bytes: Vec<u8>,
    pub replaced: Vec<NotUnderstood>,
}

/// A kind of binary file's body, `T`, its top message, and the features
/// this release knows of it.
#[derive(Debug, Clone)]
pub struct FileBody<T> {
    // Shared with every `Kept` it reads, which a kind holds for each file.
    schema: Arc<Schema>,
    descriptor: MessageDescriptor,
    kind: String,
    knows: &'static [&'static str],
    body: PhantomData<fn() -> T>,
}

impl<T: Message + Name + Default> FileBody<T> {
    /// `T` as the schemas in `descriptors` (a crate's generated
    /// `descriptors.binpb`) describe it, for a release that knows the
    /// features `knows`. Refused unless `T` is a file's top message there,
    /// marked `(yori.file)` with field 1 `repeated string required`, and
    /// every list of messages it reaches has a key.
    pub fn new(descriptors: &[u8], knows: &'static [&'static str]) -> anyhow::Result<FileBody<T>> {
        let schema = Schema::decode(descriptors)?;
        let name = T::full_name();
        let descriptor = schema.message(&name)?;
        let kind = schema.file_kind(&descriptor).with_context(|| format!("{name} isn't marked (yori.file)"))?;
        let required_first = descriptor
            .get_field(REQUIRED_FIELD)
            .is_some_and(|field| field.name() == "required" && field.is_list() && field.kind() == Kind::String);
        if !required_first {
            bail!("field 1 of {name} isn't `repeated string required`");
        }
        schema.refuse_unkeyed_lists(&descriptor)?;
        Ok(FileBody { schema: Arc::new(schema), descriptor, kind, knows, body: PhantomData })
    }

    /// `bytes`, a value of `M`'s field `field` in an item this release
    /// understood, as the UTF-8 text it is. Panics, whatever the value,
    /// when the schema doesn't mark that field `(yori.text)`: only a marked
    /// field's values that aren't UTF-8 are kept whole before they get
    /// here.
    pub fn utf8_of<M: Name>(&self, field: &str, bytes: Vec<u8>) -> String {
        self.schema.utf8_of(&M::full_name(), field, bytes)
    }

    /// The kind's name, its top message's `(yori.file)`: what a release
    /// says about a file of it that it left alone.
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// The kind as it lies on disk (`lies`), this release reading the file
    /// majors `reads`, the versioning flow's from `first_major`, and
    /// knowing the features it reads bodies with.
    pub fn file_kind(&self, reads: RangeInclusive<u32>, first_major: u32, lies: Lies) -> FileKind {
        let knows = self.knows.iter().map(|feature| feature.to_string()).collect();
        FileKind { kind: self.kind.clone(), reads, first_major, knows, lies }
    }

    /// The body as `T`, without the items this release can't understand,
    /// and what it had that this release doesn't understand. Its
    /// `required` is read first, alone: a body needing a feature this
    /// release lacks is refused before anything else of it is read. Then
    /// the whole body is decoded once, so every byte a rewrite carries is
    /// known to decode, and a write never meets one that doesn't.
    pub fn read(&self, body: &[u8]) -> Result<(T, Kept<T>), NotRead> {
        let required = required(body)?;
        NeedsFeatures::check(&required, self.knows).map_err(NotRead::NeedsFeatures)?;
        DynamicMessage::decode(self.descriptor.clone(), body).map_err(|error| NotRead::Malformed(error.to_string()))?;
        let parsed =
            parse(&self.schema, &self.descriptor, &Bytes::copy_from_slice(body)).map_err(NotRead::Malformed)?;
        let value = T::decode(parsed.understood.as_slice()).map_err(|error| NotRead::Malformed(error.to_string()))?;
        let kept = Kept {
            schema: self.schema.clone(),
            descriptor: self.descriptor.clone(),
            read: parsed.read,
            required: required.into_iter().collect(),
            body: PhantomData,
        };
        Ok((value, kept))
    }

    /// `value` as a new file's body.
    pub fn write_new(&self, value: &T) -> Result<Vec<u8>, NotWritten> {
        self.write_new_requiring(value, &BTreeSet::new())
    }

    /// As [`write_new`](Self::write_new), its `required` holding `also`
    /// too: the features of the records that follow the body in its file.
    pub fn write_new_requiring(&self, value: &T, also: &BTreeSet<String>) -> Result<Vec<u8>, NotWritten> {
        // Nothing was read, so nothing kept is replaced.
        write_body(&self.schema, &self.descriptor, &ReadMessage::default(), value, also).map(|body| body.bytes)
    }
}

/// What a body read had that this release doesn't understand, for the
/// next write of its file to carry, and the features it said it requires.
#[derive(Debug, Clone)]
pub struct Kept<T> {
    schema: Arc<Schema>,
    descriptor: MessageDescriptor,
    read: ReadMessage,
    required: BTreeSet<String>,
    body: PhantomData<fn() -> T>,
}

impl<T: Message> Kept<T> {
    /// `value` as its file's body, with everything this release read and
    /// doesn't understand carried in, as the bytes it read, but for an item
    /// kept whole whose key an item in `value` holds: replaced by it, and
    /// reported. Refused, so nothing is written, when it holds a change
    /// this can't apply.
    pub fn write(&self, value: &T) -> Result<Rewritten, NotWritten> {
        self.write_requiring(value, &BTreeSet::new())
    }

    /// As [`write`](Self::write), its `required` holding `also` too: the
    /// features of the records that follow the body in its file.
    pub fn write_requiring(&self, value: &T, also: &BTreeSet<String>) -> Result<Rewritten, NotWritten> {
        write_body(&self.schema, &self.descriptor, &self.read, value, also)
    }

    /// The features the body said it requires when it was read: what its
    /// file holds now, which a record appended to it must need no more
    /// than.
    pub fn required(&self) -> &BTreeSet<String> {
        &self.required
    }

    /// The item at `key` of the body's list `list` (a field of its top
    /// message), read and decoded, is kept whole from now on, as one this
    /// release can't understand is: for an item whose fields decode but
    /// whose values a kind can't hold. False if the list has no such item.
    pub fn keep_whole(&mut self, list: &str, key: &ItemKey) -> bool {
        let Some(field) = self.descriptor.get_field_by_name(list) else { return false };
        let items = self.read.items.get_mut(&field.number());
        let Some(item) = items.and_then(|items| items.iter_mut().find(|item| item.key == *key)) else { return false };
        item.content = ItemContent::NotUnderstood;
        true
    }

    /// Every item this release read and can't understand: a kind lists
    /// these as not understood rather than dropping them.
    pub fn not_understood(&self) -> Vec<NotUnderstood> {
        not_understood(&self.descriptor, &self.read)
    }
}

/// The body: `required` worked out from everything written, with `also`,
/// then `value` with what was read carried in.
fn write_body(
    schema: &Schema,
    descriptor: &MessageDescriptor,
    read: &ReadMessage,
    value: &impl Message,
    also: &BTreeSet<String>,
) -> Result<Rewritten, NotWritten> {
    let (rest, replaced) = write(schema, descriptor, read, &encode_without(value, REQUIRED_FIELD))?;
    // Every byte carried decoded as the body was read (`FileBody::read`).
    let written = DynamicMessage::decode(descriptor.clone(), rest.as_slice()).expect("a body written reads");
    let mut required = required_features(schema, &written);
    required.extend(also.iter().cloned());
    let mut body = Vec::new();
    for feature in required {
        body.extend(delimited(REQUIRED_FIELD, feature.as_bytes()));
    }
    body.extend(rest);
    Ok(Rewritten { bytes: body, replaced })
}

/// The features a body requires: its field 1 alone, read before anything
/// else of it.
pub(super) fn required(body: &[u8]) -> Result<Vec<String>, NotRead> {
    let fields = raw_fields(body).map_err(NotRead::Malformed)?;
    let required = fields.iter().filter(|raw| raw.number == REQUIRED_FIELD);
    let features = required.map(|raw| {
        let bytes = raw.contents.ok_or("its required features aren't text")?;
        String::from_utf8(bytes.to_vec()).map_err(|_| "a required feature isn't UTF-8")
    });
    features.collect::<Result<_, _>>().map_err(|why| NotRead::Malformed(why.to_string()))
}
