//! Chat in a session, as its machine relays it.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::Role;
use super::chat_id::Next;
use bytes::Bytes;
use serde::{Deserialize, Serialize};

/// A device by its device key: the key its connection proved.
pub type ChatDevice = [u8; 32];

/// A session's chat as its chat relay knows it, for the device asking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatStatus {
    pub chat: ChatNow,
}

/// What a session's chat is now, on its machine. `relay`, where it is
/// given, is the chat relay's identity: its machine's device key, its
/// relay key and the device key's signature of it, as the chat crate reads
/// them; a chat is opened naming it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatNow {
    Open { relay: Bytes, info: ChatInfo },
    None { relay: Bytes, next: Next },
    Waits { why: WhyWaits, waited: u64 },
}

/// Why a session's chat waits on its machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WhyWaits {
    Unreadable,
    NewerBuild,
    Roles,
    RelayKeys,
}

/// What a chat's devices were refused as passing, and may ask again now
/// (`ChatAgain`, on a watch).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Again {
    Kept,
    Unsealed,
    Room,
}

/// A chat's public facts: nothing here opens a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatInfo {
    pub id: Bytes,
    pub epoch: u64,
    pub devices: Vec<ChatDevice>,
    pub waiting: Vec<ChatDevice>,
    pub held_back: Vec<HeldBack>,
    pub you: ChatStanding,
    pub roles: Vec<(ChatDevice, Role)>,
    pub unread: u64,
}

/// A device held back from being let in again, and for how long still.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldBack {
    pub device: ChatDevice,
    pub remaining: u64,
}

/// Why a device can't follow a session's chat, as it says so itself
/// (`ChatCannotFollow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum CannotFollow {
    Commit,
    Missed,
    NoState,
    Welcome,
}

/// Where a device stands in a session's chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatStanding {
    Outside { key_packages: u32 },
    Inside,
    Behind,
    Joining { epoch: u64 },
}

/// What a device posts to a session's chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatPost {
    ToChat(Bytes),
    Add { commit: Bytes, welcome: Bytes },
    History { to: ChatDevice, piece: Bytes },
}

/// Something held for a device, as its watch passes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatItem {
    pub order: u64,
    pub at: u64,
    pub what: ChatPassed,
}

/// What an item is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatPassed {
    ToChat(Bytes),
    Welcome(Bytes),
    History(Bytes),
}

/// Why a watch of a session's chat ended: its last message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatEnd {
    NoRole,
    SessionEnded,
    NewKey,
}

/// Why a chat request was refused, as a value: nothing changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatRefusal {
    NoChat,
    AlreadyOpen,
    NotInChat { device: ChatDevice },
    StaleEpoch { epoch: u64 },
    NoRole { device: ChatDevice },
    WelcomeMissing,
    NothingAdded,
    OutsideLifetime,
    NoKeyPackage,
    HeldBack { remaining: u64 },
    CommitUnknown,
    TooBig { most: u32 },
    NotThisHome,
    Invalid { why: String },
    NotYoursToRemove { device: ChatDevice },
    HoldingTooMuch { most: u32 },
    OwnersOnly,
    ProposalPosted,
    SealedChange,
    TooManyWaiting { most: u32 },
    NotNext,
    NotKept,
    Waits { why: WhyWaits },
    NotStuck,
    NoSession,
    Restarting,
    CommitFirst { epoch: u64 },
    MachineFull { most: u64 },
    EmptyCommit,
}
