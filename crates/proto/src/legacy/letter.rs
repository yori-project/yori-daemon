//! Who let this home in on a machine.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use serde::{Deserialize, Serialize};

/// One letter: the device, the sessions it covers, and whether it is that
/// machine's own device key (decided by the daemon from the machine
/// record's key, never taken from a client).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Letter {
    pub device: [u8; 32],
    pub covers: Covers,
    pub machine_itself: bool,
}

/// The sessions a letter covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Covers {
    Every,
    Session(u64),
}
