//! A message set aside in a chat never opened,
//! `machines/<machine>/<session>/stillborn/<sequence>-g<message id>`.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::kept::KeptMessage;
use serde::{Deserialize, Serialize};

/// What a stillborn message's file starts with.
pub const MAGIC: &[u8; 8] = b"yoristbn";

/// One message set aside in a chat never opened: the file's whole body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StillbornMessage {
    pub chat: Vec<u8>,
    pub nth: u64,
    pub message: KeptMessage,
}
