//! A terminal's own status record, as its channel and its listing say it.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use serde::{Deserialize, Serialize};

/// A terminal's own status record, as its daemon keeps it: what its program
/// last said about itself, never its sub-tasks' records, and never the text it
/// sent (`title`, `msg`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStatus {
    pub state: Option<AgentState>,
    pub needs: Option<AgentNeeds>,
    pub app: Option<String>,
    pub turn: u64,
    pub live: bool,
}

/// What an agent says it is doing (agents.md, Status reporting).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AgentState {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
}

/// What a blocked agent needs from a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AgentNeeds {
    Permission,
    Question,
    Auth,
}

/// A terminal's own status record in its listing: what
/// its program last said about itself, never its sub-tasks' records, for
/// everyone who may see the terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentInfo {
    pub state: AgentState,
    pub needs: Option<AgentNeeds>,
    pub app: Option<String>,
    pub title: Option<String>,
    pub msg: Option<String>,
    pub progress: Option<u8>,
    pub turn: u64,
    pub since: u64,
    pub seen: u64,
    pub asked_at: Option<u64>,
    pub moved_since_asked: bool,
}
