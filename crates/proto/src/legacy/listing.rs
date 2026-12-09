//! Sessions, members and terminals as a snapshot lists them.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::conversation::Conversation;
use super::structure::Structure;
use super::{AgentInfo, Fingerprint, Person, Program, Role};
use serde::{Deserialize, Serialize};

/// One session in a `Snapshot` (and `Joined`): its members, by id, and its
/// terminals in the order they started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: u64,
    pub name: String,
    pub members: Vec<MemberInfo>,
    pub terminals: Vec<TerminalInfo>,
    pub structure: Structure,
    pub role: Option<Role>,
    pub shared: bool,
}

/// A member of a session, in a `Snapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberInfo {
    pub id: u64,
    pub name: String,
    pub fingerprint: Option<Fingerprint>,
    pub role: Role,
    pub watching: Vec<u64>,
    pub driving: Vec<u64>,
    pub you: bool,
}

/// One terminal in a `SessionInfo`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalInfo {
    pub id: u64,
    pub number: u32,
    pub name: Option<String>,
    pub command: String,
    pub folder: Option<String>,
    pub title: Option<String>,
    pub cols: u16,
    pub rows: u16,
    pub state: TerminalState,
    pub approximate: bool,
    pub cap_hit: bool,
    pub keep: bool,
    pub program: Option<Program>,
    pub started_by: Option<Person>,
    pub agent: Option<AgentInfo>,
    pub parent: Option<u64>,
    pub conversation: Option<Conversation>,
}

/// What a listed terminal is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TerminalState {
    Running,
    Exited { code: Option<u32> },
    Unreachable,
    Lost,
    LostKept,
}
