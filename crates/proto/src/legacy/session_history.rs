//! A session's history: its entries and the sessions whose history is kept.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::conversation::Conversation;
use super::{ControlMove, InviteEnd, Person, Role};
use serde::{Deserialize, Serialize};

/// One entry of a session's history: what happened in the
/// session, who did it and to which terminal, and when, as the session's
/// machine decided it. Never content: no input, output, titles or folders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub number: u64,
    pub at: u64,
    pub what: Happened,
}

/// What a history entry records. Each person is named as
/// the machine called them then, with their fingerprint (`None`: the
/// machine's own socket), and `you` true for the machine's owners (D26):
/// whoever reads a history is one of them.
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
        conversation: Option<Conversation>,
        folder: Option<String>,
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

/// A session removed whose history its machine still keeps: the answer to
/// `SessionsEnded`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndedSession {
    pub id: u64,
    pub name: String,
    pub ended: u64,
    pub entries: u64,
}
