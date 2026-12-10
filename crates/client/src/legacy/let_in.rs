//! The devices a home's clients let in, `let-in`: its body is a list of
//! [`LetIn`].
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use serde::{Deserialize, Serialize};

/// What the file starts with.
pub const MAGIC: &[u8; 8] = b"yorilets";

/// A device a client of the home let in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LetIn {
    pub machine: [u8; 32],
    pub sessions: Sessions,
    pub device: [u8; 32],
}

/// Which sessions of the machine a device was let into.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sessions {
    One(String),
    Every { except: Vec<String> },
}
