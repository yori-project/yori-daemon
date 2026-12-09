//! A file of the chat a home keeps of a session,
//! `machines/<machine>/<session>/kept/<chat>/<step>`: its body is a list
//! of [`Kept`].
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use serde::{Deserialize, Serialize};

/// What a kept chat's file starts with.
pub const MAGIC: &[u8; 8] = b"yorikept";

/// One thing kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kept {
    Message { order: u64, at: u64, message: KeptMessage },
    Joined { order: u64, at: u64, device: [u8; 32], added_by: [u8; 32] },
    Left { order: u64, at: u64, device: [u8; 32], by: KeptRemover },
    History { added_by: [u8; 32], messages: Vec<KeptMessage>, holes: Vec<KeptHole> },
    NotSent { after: u64, message: KeptMessage },
    MaybeNotSent { after: u64, message: KeptMessage },
}

/// A hole in a passed-on history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptHole {
    pub sender: [u8; 32],
    pub after: u64,
    pub missing: u64,
}

/// Who took a device out of the chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeptRemover {
    Machine,
    Device([u8; 32]),
    Newcomer,
}

/// A message as it is kept: what is shown of it, and its signed bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptMessage {
    pub sender: [u8; 32],
    pub sent_at: u64,
    pub counter: u64,
    pub text: String,
    pub terminal: Option<String>,
    pub signed: Vec<u8>,
}
