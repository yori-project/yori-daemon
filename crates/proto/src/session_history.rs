//! A session's history: its entries and the sessions whose history is kept.

use crate::{
    ControlMove, Conversation, HISTORY_SINCE, InviteEnd, ORCHESTRATE_SINCE, PRIVATE_MOVE_SINCE, Person, Role, shape,
};
use serde::{Deserialize, Serialize};

/// The most entries one `SessionHistory` answer carries:
/// a `limit` above it is held at it.
pub const MAX_HISTORY_PAGE: u32 = 500;

/// One entry of a session's history: what happened in the
/// session, who did it and to which terminal, and when, as the session's
/// machine decided it. Never content: no input, output, titles or folders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Its number in the session's history: 1 for the first, one more for
    /// each after it, never reused. Dropping older entries keeps the
    /// numbers of those left.
    pub number: u64,
    /// When, by the session's machine's clock: milliseconds since 1970
    /// (UTC).
    pub at: u64,
    pub what: Happened,
}

/// What a history entry records. Each person is named as
/// the machine called them then, with their fingerprint (`None`: the
/// machine's own socket), and `you` true for the machine's owners (D26):
/// whoever reads a history is one of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Happened {
    /// `who` came into the session: their first connection in it, with
    /// the role it gives them there. Not after a leave of under a minute
    /// (a reconnect, recorded as neither). With `invite`, they came with
    /// the key code of that invite, used just before: one event, never
    /// also an `InviteUsed` (the owner, 2026-11-12).
    Joined { who: Person, role: Role, invite: Option<u64> },
    /// `who` left the session: their last connection in it went, and none
    /// came back within a minute.
    Left { who: Person },
    /// `who`'s role in the session changed from `was` to `now` (`None`:
    /// no role there, taken away), by `by` where an Owner did it. A role
    /// given by an invite is its `InviteUsed`.
    Role { who: Person, was: Option<Role>, now: Option<Role>, by: Option<Person> },
    /// `by` made invite `invite` to the session, for `role`, working for
    /// `seconds`.
    InviteMade { invite: u64, by: Person, role: Role, seconds: u32 },
    /// `by` was let into the session with invite `invite`, as `role`, and
    /// didn't come into it within a minute (when they do, it is their
    /// `Joined`, with the invite).
    InviteUsed { invite: u64, by: Person, role: Role },
    /// Invite `invite` lets nobody in any more, unused: how (never
    /// [`InviteEnd::Used`], which is `InviteUsed`), and who took it away,
    /// for [`InviteEnd::Revoked`].
    InviteEnded { invite: u64, how: InviteEnd, by: Option<Person> },
    /// Control of `terminal` (its address then) moved, as every watcher of
    /// it was told ([`ServerMsg::ControlMoved`](crate::ServerMsg::ControlMoved)).
    Control { terminal: u64, address: String, moved: ControlMove },
    /// `terminal` started, by `by` (`None`: the daemon, bringing a kept
    /// one back), running `command`. With its `conversation`, and only then,
    /// the `folder` its holder started the program in, as the holder said it
    /// (`None` from a holder before revision 9): what a resume asks for. Both
    /// [`CONVERSATION_SINCE`](crate::CONVERSATION_SINCE), in the other side's
    /// shape.
    TerminalStarted {
        terminal: u64,
        address: String,
        by: Option<Person>,
        command: String,
        #[serde(
            default,
            skip_serializing_if = "shape::before_conversation",
            deserialize_with = "shape::since_conversation"
        )]
        conversation: Option<Conversation>,
        #[serde(
            default,
            skip_serializing_if = "shape::before_conversation",
            deserialize_with = "shape::since_conversation"
        )]
        folder: Option<String>,
    },
    /// Its program ended, with its exit code (`None`: ended by a signal).
    TerminalEnded { terminal: u64, address: String, code: Option<u32> },
    /// Its holder stopped without saying how it ended: lost.
    TerminalLost { terminal: u64, address: String },
    /// It was removed from the session, by `by` (`None`: the daemon, the
    /// oldest of too many exited ones).
    TerminalRemoved { terminal: u64, address: String, by: Option<Person> },
    /// It is kept (`keep`), or no longer, by `by`.
    TerminalKept { terminal: u64, address: String, keep: bool, by: Person },
    /// Entries before this one were dropped to keep within the history's
    /// bounds: `entries` of them. Always the first entry left.
    Dropped { entries: u64 },
    /// The session ended: its last terminal went. Its history is kept for
    /// 30 days from now.
    SessionEnded,

    // Version 25, never sent to an older peer.
    /// Terminal `parent` (its address then) started helper `terminal` with
    /// `yori run`, for `by`, its starter (the helper's too). In place of
    /// the helper's `TerminalStarted`.
    HelperStarted { terminal: u64, address: String, parent: u64, parent_address: String, by: Person },
    /// `by` typed into `terminal` as an agent does (`yori send`, `yori
    /// keys`), from terminal `from` (its address then) when the call came
    /// from one. Never what was typed. One entry per caller (terminal and
    /// person), terminal and minute:
    /// `times` sends and keys, the first at the entry's `at`, the last at
    /// `last`. While its minute is open the entry may come again, with the
    /// same number and a higher count: it replaces the one held.
    TypedInto {
        terminal: u64,
        address: String,
        by: Person,
        from: Option<u64>,
        from_address: Option<String>,
        times: u64,
        last: u64,
    },
    /// Typing entries (`TypedInto`) before this one were dropped: a
    /// session keeps only its newest 500, apart from its other entries'
    /// bounds. `entries` of them; where
    /// the newest of those was.
    TypingDropped { entries: u64 },

    // Version 27, never sent to an older peer.
    /// `by`, an Owner of the session, took `terminal` (`address` here) into
    /// a private session of their own, where it is `to` now. In the session it
    /// left; never content. **No longer recorded**: read back from a history
    /// written before.
    TakenPrivate { terminal: u64, address: String, to: String, by: Person },
}

impl Happened {
    /// The version that added it: a peer of an older one is never sent it.
    pub fn since(&self) -> u32 {
        match self {
            Happened::HelperStarted { .. } | Happened::TypedInto { .. } | Happened::TypingDropped { .. } => {
                ORCHESTRATE_SINCE
            }
            Happened::TakenPrivate { .. } => PRIVATE_MOVE_SINCE,
            Happened::Control { moved, .. } => moved.how.since().max(HISTORY_SINCE),
            _ => HISTORY_SINCE,
        }
    }
}

/// A session removed whose history its machine still keeps: the answer to
/// `SessionsEnded`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndedSession {
    pub id: u64,
    pub name: String,
    /// When it ended, in milliseconds since 1970: its history is deleted
    /// 30 days after.
    pub ended: u64,
    /// How many entries its history has.
    pub entries: u64,
}
