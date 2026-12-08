//! Invites: what one is, how joining with one went, and how one ended.

use crate::{MemberSession, Role, shape};
use serde::{Deserialize, Serialize};

/// How long an invite's key code works when `yori invite` names no time,
/// in seconds: 10 minutes.
pub const INVITE_SECONDS: u32 = 10 * 60;

/// The longest an invite may work, in seconds: an hour.
pub const MAX_INVITE_SECONDS: u32 = 60 * 60;

/// How an invite came to let nobody in any more.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InviteEnd {
    /// It was used: `by` (as this machine calls them now) joined.
    Used { by: String },
    /// Its time ran out.
    Expired,
    /// An Owner took it away (`InviteRemove`).
    Revoked,
    /// Three joins with it failed.
    Failed,
    /// Its session ended.
    SessionEnded,
}

/// A live invite (the reply to `Invites`, and `Inviting`):
/// never its key code, which the daemon doesn't keep.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteInfo {
    pub id: u64,
    pub session: u64,
    /// The session's name, while it has terminals listed.
    pub session_name: Option<String>,
    /// What it grants there: a Viewer or an Editor.
    pub role: Role,
    /// When its key code stops working, in seconds since 1970.
    pub expires: u64,
    /// Joins left (one).
    pub uses: u32,
    /// Its joins taken, of three, one under way among them: a join is taken
    /// before its inviter is asked, and never given back.
    pub failures: u32,
    /// A connection waits to confirm who joins with it: without one, a
    /// join is refused ("nobody is there to let you in").
    pub waiting: bool,
    /// Seconds left before it expires, by the machine's own clock as it
    /// answered, so a countdown needs no other clock.
    /// Version 20, in the other side's shape: `None` from an older daemon.
    #[serde(default, skip_serializing_if = "shape::before_20", deserialize_with = "shape::since_20")]
    pub expires_in: Option<u32>,
    /// An invite for someone outside this machine's networks: the `y1:`
    /// address they join at. [`RELAY_SINCE`](crate::RELAY_SINCE), in the other side's shape.
    #[serde(default, skip_serializing_if = "shape::before_relay", deserialize_with = "shape::since_relay")]
    pub anywhere: Option<String>,
}

/// How a join with an invite ended (`JoinEnded`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum JoinOutcome {
    /// They were let in, and are a member of the session now.
    LetIn,
    /// They weren't, and why ("the codes didn't match: nothing was
    /// recorded"). Nothing was recorded.
    Refused(String),
}

/// What a machine gives the home that dials it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Gives {
    /// Owner of that machine: this home's key is one of its devices.
    Owner,
    /// A role in each of these sessions there.
    Sessions(Vec<MemberSession>),
}
