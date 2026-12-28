//! What stops a file request, told as a value to a client that reads it
//! and in words to any other. A client that lists `not-there` alone reads
//! a value only for a listing or a read: anything else it asks for is
//! refused in words, as when it was built.

use crate::{Conn, files};
use anyhow::Result;
use yori_proto::{Refusal, ServerMsg, capability};

/// Only the machine's Owner may, and whoever asked isn't.
#[derive(Debug)]
pub(super) struct OwnersOnly {
    /// What, in words that follow "can".
    pub(super) what: &'static str,
}

impl std::fmt::Display for OwnersOnly {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "only an owner of this machine can {}", self.what)
    }
}

impl std::error::Error for OwnersOnly {}

/// A listing's or a read's error `e`, answering request `id`: nothing at
/// its path as a value, to a client that lists `not-there`; else `e`.
pub(crate) fn told_nothing_there(conn: &Conn, id: u64, e: anyhow::Error) -> Result<ServerMsg> {
    match refusal_of(&e) {
        Some(refusal @ Refusal::NotThere { .. }) if conn.listed(capability::NOT_THERE) => {
            Ok(ServerMsg::Refused { id, refusal })
        }
        _ => Err(e),
    }
}

/// Any file operation's error `e`, answering request `id`: as a value,
/// where it is one, to a client that lists `file-ops`; else `e`.
pub(crate) fn told_as_a_value(conn: &Conn, id: u64, e: anyhow::Error) -> Result<ServerMsg> {
    match refusal_of(&e) {
        Some(refusal) if conn.listed(capability::FILE_OPS) => Ok(ServerMsg::Refused { id, refusal }),
        _ => Err(e),
    }
}

/// The value `e` is, if it is one. A path that isn't UTF-8 is told in
/// words, so a value's path is always exactly the one meant.
pub(super) fn refusal_of(e: &anyhow::Error) -> Option<Refusal> {
    if e.is::<OwnersOnly>() {
        return Some(Refusal::NotAllowed);
    }
    if let Some(nothing) = e.downcast_ref::<files::NotThere>() {
        return nothing.path.to_str().map(|path| Refusal::NotThere { path: path.to_owned() });
    }
    if let Some(there) = e.downcast_ref::<files::AlreadyExists>() {
        return there.path.to_str().map(|path| Refusal::AlreadyExists { path: path.to_owned() });
    }
    let full = e.downcast_ref::<files::NotEmpty>()?;
    full.path.to_str().map(|path| Refusal::NotEmpty { path: path.to_owned() })
}
