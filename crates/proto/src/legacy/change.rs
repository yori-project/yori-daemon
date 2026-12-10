//! The changes to a snapshot's sessions that events carry.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::structure::{Pins, Structure};
use super::{MemberInfo, Person, Role, SessionInfo, TerminalInfo};
use serde::{Deserialize, Serialize};

/// Where a client got to, to resume from on another connection: the
/// daemon's epoch and the `seq` of the last event it applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resume {
    pub epoch: u64,
    pub seq: u64,
}

/// One change to the sessions a connection may see, in order.
// A terminal's listing is the big one, as it is in 0.1.1.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Change {
    SessionAdded(SessionInfo),
    SessionRemoved { session: u64 },
    Member { session: u64, member: MemberInfo },
    MemberLeft { session: u64, member: u64 },
    Terminal { session: u64, terminal: TerminalInfo },
    TerminalRemoved { session: u64, terminal: u64 },
    Structure { session: u64, structure: Structure },
    Pins(Pins),
    Machines,
    Role { session: u64, role: Role },
    Shared { session: u64, shared: bool },
    TakenPrivate { session: u64, terminal: u64, by: Person, to: Option<u64> },
}
