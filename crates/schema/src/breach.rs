//! What `yori-schema check` refuses: each rule, and one refusal of it.

use std::fmt;

/// A rule `yori-schema check` holds every change to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// The generated code and descriptors are what the schemas make.
    GeneratedCode,
    /// Every schema's package is `yori.<protocol>.m<major>`.
    PackageName,
    /// A major's package stays until the release after the next major's.
    MajorRemoved,
    /// A message is never removed within a major.
    MessageRemoved,
    /// An enum is never removed within a major.
    EnumRemoved,
    /// A `oneof` is never removed within a major.
    OneofRemoved,
    /// A field is never removed within a major, only marked `deprecated`.
    FieldRemoved,
    /// A field's number, type, label and `oneof` never change.
    FieldChanged,
    /// A reserved number or name is never used again.
    ReservedReused,
    /// A reserved number or name stays reserved within a major.
    ReservedRemoved,
    /// Within a major, a file's `(yori.file)` kind, a record's
    /// `(yori.record)` kind, a released list's
    /// `(yori.key)` and a `(yori.requires)` or `(yori.value_requires)`
    /// never change, and `(yori.text)` is never added to a released field.
    OptionChanged,
    /// `(yori.key)` is on a singular integer, string or bytes field, in no
    /// `oneof`, of a list's items or a map's values.
    KeyMisplaced,
    /// `(yori.text)` is on a `bytes` field of a file schema's message that
    /// is inside a keyed list's items, a map's values or a record, so a
    /// value that isn't UTF-8 has an item to be kept whole in.
    TextMisplaced,
    /// Every schema is `syntax = "proto3";`.
    Syntax,
    /// An enum value is never removed within a major.
    EnumValueRemoved,
    /// An enum value's number never changes.
    EnumValueRenumbered,
    /// Every enum's zero is its `…_UNSPECIFIED`.
    EnumZeroNotUnspecified,
    /// A file's top message, marked `(yori.file)`, is in a file schema's
    /// package, names a kind no other does, and its field 1 is `repeated
    /// string required`.
    FileTopMessage,
    /// A record, marked `(yori.record)`, is in a file schema's package,
    /// names a kind of file a top message of its package has, and isn't a
    /// top message itself.
    FileRecord,
    /// In a file schema, a `oneof` has its message to itself.
    OneofNotAlone,
    /// In a file schema, every list of messages has one key, in its items.
    ListWithoutKey,
    /// In a file schema, a `oneof` gains a case, or an enum a value, only
    /// inside a keyed list's items, a map's values or a record, or behind a
    /// required feature.
    GrowthOutsideKeyedItems,
    /// A capability is never removed within a major.
    CapabilityRemoved,
}

/// One refusal: the rule, where (a schema's full name, a capability or a
/// file), and what was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Breach {
    pub rule: Rule,
    pub at: String,
    pub found: String,
}

impl Breach {
    pub(crate) fn new(rule: Rule, at: impl Into<String>, found: impl Into<String>) -> Breach {
        Breach { rule, at: at.into(), found: found.into() }
    }
}

impl fmt::Display for Breach {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.at, self.found)
    }
}
