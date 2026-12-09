//! A home's record of a session's chats,
//! `machines/<machine>/<session>/chats`.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use serde::{Deserialize, Serialize};

/// What the record starts with.
pub const MAGIC: &[u8; 8] = b"yorichts";

/// A session's chats as the home had them: the file's whole body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatsRecord {
    pub entries: Vec<ChatEntry>,
    pub chats_let_go: u64,
}

/// One chat of a session, as the home had it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatEntry {
    pub id: Vec<u8>,
    pub epoch: u64,
    pub came_in: Vec<CameIn>,
    pub rejoins_let_go: u64,
}

/// One time the home came into a chat, with the number it gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CameIn {
    pub sequence: u64,
    pub how: How,
}

/// How the home came into a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum How {
    Opened,
    Joined { by: [u8; 32], machine_itself: bool, accepted: bool, order: u64 },
}
