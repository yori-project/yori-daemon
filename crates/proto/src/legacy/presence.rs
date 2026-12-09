//! Who is at one terminal, on its channel.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::{Fingerprint, Role};
use serde::{Deserialize, Serialize};

/// One terminal's presence, on its channel: its size, who
/// drives it, and every member of its session with whether they watch it
/// and whether they drive it. Sent on every change to any of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Presence {
    pub members: Vec<Present>,
    pub driver: Option<u64>,
    pub cols: u16,
    pub rows: u16,
}

/// A member of a session as one terminal's `Presence` shows them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Present {
    pub id: u64,
    pub name: String,
    pub fingerprint: Option<Fingerprint>,
    pub role: Role,
    pub watching: bool,
    pub driving: bool,
    pub looking: bool,
    pub asking: bool,
    pub you: bool,
    pub ask_order: Option<u32>,
}

/// A member of a session: one connection, with the role its grant gives
/// there. Listings show each as a `MemberInfo` (with what they watch
/// and drive across the session), a terminal's `Presence` as a
/// `Present` (whether they watch and drive that terminal).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub id: u64,
    pub name: String,
    pub fingerprint: Option<Fingerprint>,
    pub role: Role,
}
