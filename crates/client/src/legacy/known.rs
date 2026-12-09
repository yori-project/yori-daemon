//! The devices a home knows in a session,
//! `machines/<machine>/<session>/known`.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use serde::{Deserialize, Serialize};

/// What the file starts with.
pub const MAGIC: &[u8; 8] = b"yoriknow";

/// The devices the home knows in a session: the file's whole body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known {
    pub chat: Vec<u8>,
    pub devices: Vec<[u8; 32]>,
    pub accepted: Vec<Accepted>,
}

/// A device a person accepted, for the chat its welcome was to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accepted {
    pub chat: Vec<u8>,
    pub device: [u8; 32],
}
