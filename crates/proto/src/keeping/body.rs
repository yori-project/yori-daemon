//! A binary file's body: its kind's top message, read as the value this
//! release works with and as what a rewrite carries, and written, `required`
//! and all, only through here.

use std::marker::PhantomData;

use anyhow::{Context, bail};
use prost::{Message, Name};
use prost_reflect::bytes::Bytes;
use prost_reflect::{DynamicMessage, Kind, MessageDescriptor};

use super::not_read::{NeedsFeatures, NotRead};
use super::not_understood::{NotUnderstood, not_understood};
use super::not_written::NotWritten;
use super::read::{ReadMessage, parse};
use super::required::required_features;
use super::schema::Schema;
use super::wire::{delimited, raw_fields};
use super::write::{encode_without, write};

/// Field 1 of every file's top message: the features a reader must know.
const REQUIRED_FIELD: u32 = 1;

/// A kind of binary file's body, `T`, its top message, and the features
/// this release knows of it.
#[derive(Debug, Clone)]
pub struct FileBody<T> {
    schema: Schema,
    descriptor: MessageDescriptor,
    kind: String,
    knows: &'static [&'static str],
    body: PhantomData<fn() -> T>,
}

/// What a body read had that this release doesn't understand, for the
/// next write of its file to carry.
#[derive(Debug, Clone)]
pub struct Kept<T> {
    schema: Schema,
    descriptor: MessageDescriptor,
    read: ReadMessage,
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
        Ok(FileBody { schema, descriptor, kind, knows, body: PhantomData })
    }

    /// The kind's name, its top message's `(yori.file)`: what a release
    /// says about a file of it that it left alone.
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// The body as `T`, without the items this release can't understand,
    /// and what it had that this release doesn't understand. Its
    /// `required` is read first, alone: a body needing a feature this
    /// release lacks is refused before anything else of it is read. Then
    /// the whole body is decoded once, so every byte a rewrite carries is
    /// known to decode, and a write never meets one that doesn't.
    pub fn read(&self, body: &[u8]) -> Result<(T, Kept<T>), NotRead> {
        NeedsFeatures::check(&required(body)?, self.knows).map_err(NotRead::NeedsFeatures)?;
        DynamicMessage::decode(self.descriptor.clone(), body).map_err(|error| NotRead::Malformed(error.to_string()))?;
        let parsed =
            parse(&self.schema, &self.descriptor, &Bytes::copy_from_slice(body)).map_err(NotRead::Malformed)?;
        let value = T::decode(parsed.understood.as_slice()).map_err(|error| NotRead::Malformed(error.to_string()))?;
        let kept = Kept {
            schema: self.schema.clone(),
            descriptor: self.descriptor.clone(),
            read: parsed.read,
            body: PhantomData,
        };
        Ok((value, kept))
    }

    /// `value` as a new file's body.
    pub fn write_new(&self, value: &T) -> Result<Vec<u8>, NotWritten> {
        write_body(&self.schema, &self.descriptor, &ReadMessage::default(), value)
    }
}

impl<T: Message> Kept<T> {
    /// `value` as its file's body, with everything this release read and
    /// doesn't understand carried in, as the bytes it read. Refused, so
    /// nothing is written, when it holds a change this can't apply.
    pub fn write(&self, value: &T) -> Result<Vec<u8>, NotWritten> {
        write_body(&self.schema, &self.descriptor, &self.read, value)
    }

    /// Every item this release read and can't understand: a kind lists
    /// these as not understood rather than dropping them.
    pub fn not_understood(&self) -> Vec<NotUnderstood> {
        not_understood(&self.descriptor, &self.read)
    }
}

/// The body: `required` worked out from everything written, then `value`
/// with what was read carried in.
fn write_body(
    schema: &Schema,
    descriptor: &MessageDescriptor,
    read: &ReadMessage,
    value: &impl Message,
) -> Result<Vec<u8>, NotWritten> {
    let rest = write(schema, descriptor, read, &encode_without(value, REQUIRED_FIELD))?;
    // Every byte carried decoded as the body was read (`FileBody::read`).
    let written = DynamicMessage::decode(descriptor.clone(), rest.as_slice()).expect("a body written reads");
    let mut body = Vec::new();
    for feature in required_features(schema, &written) {
        body.extend(delimited(REQUIRED_FIELD, feature.as_bytes()));
    }
    body.extend(rest);
    Ok(body)
}

/// The features a body requires: its field 1 alone, read before anything
/// else of it.
fn required(body: &[u8]) -> Result<Vec<String>, NotRead> {
    let fields = raw_fields(body).map_err(NotRead::Malformed)?;
    let required = fields.iter().filter(|raw| raw.number == REQUIRED_FIELD);
    let features = required.map(|raw| {
        let bytes = raw.contents.ok_or("its required features aren't text")?;
        String::from_utf8(bytes.to_vec()).map_err(|_| "a required feature isn't UTF-8")
    });
    features.collect::<Result<_, _>>().map_err(|why| NotRead::Malformed(why.to_string()))
}
