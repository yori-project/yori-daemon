//! History format 1's entries, in the shape 0.1.1 still reads them: the
//! client protocol's at version 36, before a terminal's start said its
//! conversation and folder. Only `Happened::TerminalStarted` differs from
//! [`super::Happened`].
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::{ControlMove, InviteEnd, Person, Role};
use serde::{Deserialize, Serialize};

/// One entry of a format 1 history file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub number: u64,
    pub at: u64,
    pub what: Happened,
}

/// What a format 1 history entry records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Happened {
    Joined {
        who: Person,
        role: Role,
        invite: Option<u64>,
    },
    Left {
        who: Person,
    },
    Role {
        who: Person,
        was: Option<Role>,
        now: Option<Role>,
        by: Option<Person>,
    },
    InviteMade {
        invite: u64,
        by: Person,
        role: Role,
        seconds: u32,
    },
    InviteUsed {
        invite: u64,
        by: Person,
        role: Role,
    },
    InviteEnded {
        invite: u64,
        how: InviteEnd,
        by: Option<Person>,
    },
    Control {
        terminal: u64,
        address: String,
        moved: ControlMove,
    },
    TerminalStarted {
        terminal: u64,
        address: String,
        by: Option<Person>,
        command: String,
    },
    TerminalEnded {
        terminal: u64,
        address: String,
        code: Option<u32>,
    },
    TerminalLost {
        terminal: u64,
        address: String,
    },
    TerminalRemoved {
        terminal: u64,
        address: String,
        by: Option<Person>,
    },
    TerminalKept {
        terminal: u64,
        address: String,
        keep: bool,
        by: Person,
    },
    Dropped {
        entries: u64,
    },
    SessionEnded,
    HelperStarted {
        terminal: u64,
        address: String,
        parent: u64,
        parent_address: String,
        by: Person,
    },
    TypedInto {
        terminal: u64,
        address: String,
        by: Person,
        from: Option<u64>,
        from_address: Option<String>,
        times: u64,
        last: u64,
    },
    TypingDropped {
        entries: u64,
    },
    TakenPrivate {
        terminal: u64,
        address: String,
        to: String,
        by: Person,
    },
}
