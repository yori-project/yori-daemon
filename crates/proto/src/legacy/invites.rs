//! Invites: what one is, how joining with one went, and how one ended.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use super::{MemberSession, Role};
use serde::{Deserialize, Serialize};

/// How an invite came to let nobody in any more.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InviteEnd {
    Used { by: String },
    Expired,
    Revoked,
    Failed,
    SessionEnded,
}

/// A live invite (the reply to `Invites`, and `Inviting`):
/// never its key code, which the daemon doesn't keep.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteInfo {
    pub id: u64,
    pub session: u64,
    pub session_name: Option<String>,
    pub role: Role,
    pub expires: u64,
    pub uses: u32,
    pub failures: u32,
    pub waiting: bool,
    pub expires_in: Option<u32>,
    pub anywhere: Option<String>,
}

/// How a join with an invite ended (`JoinEnded`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum JoinOutcome {
    LetIn,
    Refused(String),
}

/// What a machine gives the home that dials it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Gives {
    Owner,
    Sessions(Vec<MemberSession>),
}
