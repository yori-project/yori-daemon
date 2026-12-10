//! **Legacy**: the chat folder's files at format 1, 0.1.1's, frozen.
//!
//! A copy of the bodies of the files the client keeps in a home's chat
//! folder, as 0.1.1 encodes them (postcard, which is positional, so a
//! field added to one of the client's own types would change its bytes:
//! legacy can't use them), one module for each kind of file. Signed
//! messages and the MLS library's state stay bytes here, as they are in
//! the files.
//!
//! Each such file is a header, then its body: the kind's eight-byte magic
//! (each module's `MAGIC`), then [`FORMAT`] as a big-endian `u32`, framed
//! by `yori_net::file_format`. The other files of the chat folder (the
//! chat key, counters, marks, ids, key packages, pieces) have no format of
//! their own and are not here.
//!
//! **Frozen:** nothing here ever changes, since it must keep reading
//! exactly what 0.1.1 wrote; the golden bytes captured from 0.1.1
//! (`golden/0.1.1/`) hold it to that. Only this crate's readers of format
//! 1 use it ([`to_wire`], each body as this release's message of its
//! kind), and it is deleted with legacy, in the release after the next
//! protocol major.
#![allow(
    missing_docs,
    reason = "a frozen copy cut to its shape: each type says what it is, and its fields and variants are only what \
              0.1.1 named them"
)]

pub(crate) mod cannot_follow;
pub(crate) mod chat_state;
pub(crate) mod chats_record;
pub(crate) mod kept;
pub(crate) mod known;
pub(crate) mod let_in;
pub(crate) mod stillborn;
pub(crate) mod to_wire;

#[cfg(test)]
pub(crate) mod samples;
#[cfg(test)]
mod tests;

/// The format number every legacy chat file says after its magic: 1, the
/// only one 0.1.1 wrote or read.
pub const FORMAT: u32 = 1;
