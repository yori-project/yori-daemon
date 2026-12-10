//! Keeping what a release doesn't understand of the files Yori keeps: the
//! helpers every kind of file is read and written through, so a release
//! that reads a file a later release of its file major wrote writes back
//! every field, item and key it doesn't know, and one that lacks a feature
//! the file requires leaves the file alone.
//!
//! - **Binary files**, whose bodies are Protocol Buffers: a kind's
//!   [`FileBody`] reads a body as its generated type, without the items it
//!   can't understand, and keeps what it read in a [`Kept`]. [`Kept::write`]
//!   (and [`FileBody::write_new`] for a new file) writes the next value
//!   with everything not understood carried in as the bytes read: fields
//!   it doesn't know, recursively; a keyed list's items matched by their
//!   `(yori.key)` and a map's values by their key; an item it can't
//!   understand (an enum number or `oneof` case it doesn't know, or a
//!   value of a field marked `(yori.text)` that isn't UTF-8, which
//!   [`FileBody::utf8_of`] reads as text otherwise) written back whole, in
//!   its place, unless an item this
//!   release writes at its key replaces it, reported in [`Rewritten`]. It
//!   works out the body's `required` itself, and refuses ([`NotWritten`])
//!   a change it can't apply rather than drop it. A [`FileRecord`] reads a record, or keeps
//!   the bytes of one it can't understand, and writes a new one with the
//!   features it requires, for the kind to add to its file's `required`
//!   ([`Kept::write_requiring`]), as it works out a kept one's.
//! - **Text files**, in JSON: [`OtherKeys`] on every struct that is
//!   rewritten and [`OrUnknown`] on every enum, read through
//!   [`read_json`].
//!
//! Both say why a file isn't read in a [`NotRead`]: a feature it requires
//! that this release lacks ([`NeedsFeatures`]: leave the file alone, say
//! so, never write it), or a body that doesn't decode. A file's header
//! and its file major are each kind's own, read before its body, and each
//! kind says them once as a [`FileKind`]: where its files lie and what
//! this release reads of it, which a hand-over checks every file on disk
//! by.

mod body;
mod file_kind;
mod keys;
mod not_read;
mod not_understood;
mod not_written;
mod read;
mod record;
mod required;
mod schema;
mod text;
mod understood;
mod wire;
mod write;

pub use body::{FileBody, Kept, Rewritten};
pub use file_kind::{Body, FileKind, Lies, OnDisk, Step};
pub use keys::ItemKey;
pub use not_read::{NeedsFeatures, NotRead};
pub use not_understood::NotUnderstood;
pub use not_written::NotWritten;
pub use record::{FileRecord, Record, WrittenRecord};
pub use schema::declared_file_kinds;
pub use text::{OrUnknown, OtherKeys, read_json};
