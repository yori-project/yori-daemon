//! A chat's state, `chats/<id>/state`: the MLS library's state and what
//! the client must not lose between two steps.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use serde::{Deserialize, Serialize};

/// What a chat's state file starts with.
pub const MAGIC: &[u8; 8] = b"yorihome";

/// One chat's state file: its whole body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatState {
    pub group: Vec<u8>,
    pub taken: u64,
    pub joined: Option<JoinedBy>,
    pub opened: bool,
    pub unordered: Vec<Unordered>,
    pub change: Option<WaitingChange>,
    pub adding: Option<Adding>,
    pub asked: bool,
    pub fetched: Vec<Fetched>,
    pub removing: Option<[u8; 32]>,
}

/// A waiting device's key package, taken and not yet added with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fetched {
    pub device: [u8; 32],
    pub key_package: Vec<u8>,
}

/// How a home came into the chat, unless it made it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinedBy {
    pub order: u64,
    pub added_by: [u8; 32],
    pub gathering: bool,
}

/// A message the home sealed that hasn't come back ordered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unordered {
    pub ciphertext: Vec<u8>,
    pub message: Vec<u8>,
    pub epoch: u64,
    pub by: ClientId,
    pub posting: Posting,
}

/// A client of the home, by its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientId(pub [u8; 16]);

/// How a message set aside is posted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Posting {
    AsSealed,
    SealAgain { relay_epoch: u64 },
}

/// The commit the home built that hasn't come back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitingChange {
    pub epoch: u64,
    pub commit: Vec<u8>,
    pub welcome: Option<Vec<u8>>,
}

/// The device the home is letting in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Adding {
    pub device: [u8; 32],
    pub key_package: Vec<u8>,
    pub passing: Option<Vec<Vec<u8>>>,
    pub added_at: Option<u64>,
}
