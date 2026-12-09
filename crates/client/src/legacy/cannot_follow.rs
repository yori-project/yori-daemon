//! What a home can't follow of a session's chat,
//! `machines/<machine>/<session>/cannot-follow`.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use serde::{Deserialize, Serialize};

/// What the mark starts with.
pub const MAGIC: &[u8; 8] = b"yoricant";

/// That the home can't follow a chat: the file's whole body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CannotFollowMark {
    pub chat: Vec<u8>,
    pub epoch: u64,
    pub why: CannotFollow,
    pub at: u64,
}

/// Why a device can't follow a session's chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CannotFollow {
    Commit,
    Missed,
    NoState,
    Welcome,
}
