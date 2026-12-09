//! **Legacy**: a relayed chat's files as 0.1.1 keeps them, frozen. Its hot
//! file and its cold file at format 1, postcard after their headers, and
//! each item of a format-1 cold file, postcard with no header. Read only:
//! each is turned into its file's message of this release
//! ([`to_wire`]), and the chat is written in this release's formats
//! before the daemon answers anyone.
//!
//! **Frozen:** nothing here ever changes, since it must read exactly what
//! 0.1.1 wrote; the golden bytes captured from 0.1.1 (`golden/0.1.1/`)
//! hold it to that. It is deleted with legacy, in the release after the
//! next protocol major.

mod to_wire;
#[cfg(test)]
pub(in crate::chat_relay) mod written;

use crate::wire::yori::files::m1 as wire;
use bytes::Bytes;
use serde::Deserialize;
#[cfg(test)]
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use yori_proto::legacy::chat::{CannotFollow, ChatDevice, ChatPassed};

/// The format 0.1.1's hot and cold files are in, and so the items of its
/// cold files.
pub(super) const FORMAT: u32 = 1;

/// A format-1 hot file's body as this release's hot file.
pub(super) fn read_hot(body: &[u8]) -> Result<wire::ChatRelayHot, String> {
    postcard::from_bytes::<HotFile>(body).map(HotFile::into_wire).map_err(|e| e.to_string())
}

/// A format-1 cold file's body as this release's cold file.
pub(super) fn read_cold(body: &[u8]) -> Result<wire::ChatRelayCold, String> {
    postcard::from_bytes::<ColdFile>(body).map(ColdFile::into_wire).map_err(|e| e.to_string())
}

/// An item of a format-1 cold file as this release's item.
pub(super) fn read_item(bytes: &[u8]) -> Result<wire::ChatRelayItem, String> {
    postcard::from_bytes::<Held>(bytes).map(Held::into_wire).map_err(|e| e.to_string())
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq, Serialize))]
pub(in crate::chat_relay) struct HotFile {
    id: Vec<u8>,
    generation: u64,
    next_order: u64,
    followers: Vec<(ChatDevice, Follower)>,
    recent: Recent,
    reads: Reads,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq, Serialize))]
struct Follower {
    taken: u64,
    until: Option<u64>,
    again_from: Option<u64>,
    behind: bool,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq, Serialize))]
struct Recent(VecDeque<([u8; 32], Posted)>);

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq, Serialize))]
struct Posted {
    order: u64,
    at: u64,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq, Serialize))]
struct Reads {
    marks: BTreeMap<Reader, Mark>,
    lately: VecDeque<(u64, Reader)>,
    forgotten_through: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[cfg_attr(test, derive(Debug, Serialize))]
enum Reader {
    Owners,
    Member(ChatDevice),
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq, Serialize))]
struct Mark {
    through: u64,
    unread: u64,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq, Serialize))]
pub(in crate::chat_relay) struct ColdFile {
    id: Vec<u8>,
    relay_identity: Vec<u8>,
    cold: Cold,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq, Serialize))]
struct Cold {
    relay_state: Vec<u8>,
    key_packages: BTreeMap<ChatDevice, Vec<Bytes>>,
    fetched: BTreeMap<(ChatDevice, ChatDevice), Bytes>,
    asked: BTreeSet<ChatDevice>,
    unfollowable: Unfollowable,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq, Serialize))]
struct Unfollowable {
    commits: VecDeque<Reported>,
    let_in: BTreeMap<ChatDevice, LetIn>,
    reported: BTreeMap<ChatDevice, (CannotFollow, u64)>,
    holds: Holds,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq, Serialize))]
struct Reported {
    epoch: u64,
    order: u64,
    by: ChatDevice,
    devices: BTreeSet<ChatDevice>,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq, Serialize))]
struct LetIn {
    epoch: u64,
    welcome: u64,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq, Serialize))]
struct Holds(BTreeMap<ChatDevice, ReAdd>);

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq, Serialize))]
struct ReAdd {
    next_wait: u64,
    hold: Option<Hold>,
    undo: Option<Undo>,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq, Serialize))]
struct Hold {
    ends_at: u64,
    length: u64,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq, Serialize))]
struct Undo {
    epoch: u64,
    wait_before: u64,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq, Serialize))]
pub(in crate::chat_relay) struct Held {
    order: u64,
    at: u64,
    from: Option<ChatDevice>,
    to: To,
    what: ChatPassed,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq, Serialize))]
enum To {
    Everyone,
    Device(ChatDevice),
}
