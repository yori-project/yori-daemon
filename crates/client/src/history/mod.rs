//! A session's **history**, as its machine's
//! daemon records it and tells it: [`crate::Client::session_history`],
//! [`crate::Client::ended_sessions`] and [`crate::Client::history_news`].
//! Every entry is the daemon's word, as values (who, how, which terminal,
//! when): nothing here is worked out or worded (D27). The app's history
//! tab and `yori history` both word these.

mod local_offset;
pub mod words;

use crate::sharing::{InviteEnd, InviteId};
use crate::{ControlMove, Conversation, Person, Role, SessionId, TerminalId};

/// One entry of a session's history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    /// Its number in the session's history: 1 for the first, one more for
    /// each after, never reused (older ones dropped keep these).
    pub number: u64,
    /// When, by the session's machine's clock: milliseconds since 1970 (UTC).
    pub at: u64,
    /// What happened.
    pub what: Happened,
}

/// What a history entry records. People are named as the session's
/// machine called them then; `is_you` marks that machine's owners (whoever
/// reads a history is one of them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Happened {
    /// `who` came into the session, with `role` there; with `invite`,
    /// with that key code, used as they came (one event).
    Joined {
        /// Who came.
        who: Person,
        /// The role they have there.
        role: Role,
        /// The invite whose key code they came with.
        invite: Option<InviteId>,
    },
    /// `who` left the session (and didn't come back within a minute).
    Left {
        /// Who left.
        who: Person,
    },
    /// `who`'s role there went from `was` to `now` (`None`: none, taken
    /// away), by `by` where an owner did it.
    Role {
        /// Whose role.
        who: Person,
        /// What it was.
        was: Option<Role>,
        /// What it is now.
        now: Option<Role>,
        /// The owner who changed it, if one did.
        by: Option<Person>,
    },
    /// `by` made an invite, for `role`, working `seconds`.
    InviteMade {
        /// Which invite.
        invite: InviteId,
        /// Who made it.
        by: Person,
        /// The role it gives.
        role: Role,
        /// How long it works for.
        seconds: u32,
    },
    /// `by` was let in with an invite, as `role`, and didn't come into
    /// the session within a minute.
    InviteUsed {
        /// Which invite.
        invite: InviteId,
        /// Who joined with it.
        by: Person,
        /// The role it gave them.
        role: Role,
    },
    /// An invite lets nobody in any more, unused: how, and who took it
    /// away, if someone did.
    InviteEnded {
        /// Which invite.
        invite: InviteId,
        /// How it ended.
        how: InviteEnd,
        /// The owner who revoked it.
        by: Option<Person>,
    },
    /// Control of a terminal moved, as its watchers were told.
    Control {
        /// Which terminal.
        terminal: TerminalId,
        /// Its address then (`api/1`).
        address: String,
        /// How control moved.
        moved: ControlMove,
    },
    /// A terminal started, by `by` (`None`: the daemon brought a kept one
    /// back), running `command`.
    TerminalStarted {
        /// Which terminal.
        terminal: TerminalId,
        /// Its address.
        address: String,
        /// Who started it.
        by: Option<Person>,
        /// Its command, as listings show it.
        command: String,
        /// The agent's conversation it ran, when it started with one
        /// ([`crate::Feature::Conversation`]).
        conversation: Option<Conversation>,
        /// With a conversation, and only then, the folder its program
        /// started in, as its machine's holder said it: where a resume
        /// asks to run.
        folder: Option<std::path::PathBuf>,
    },
    /// A terminal's program ended, with its exit code (`None`: a signal).
    TerminalEnded {
        /// Which terminal.
        terminal: TerminalId,
        /// Its address.
        address: String,
        /// Its exit code.
        code: Option<u32>,
        /// Who ended it, when a person's end did (`None`: it ended by
        /// itself, or its daemon didn't say).
        by: Option<Person>,
    },
    /// A terminal was lost: its holder stopped without saying how.
    TerminalLost {
        /// Which terminal.
        terminal: TerminalId,
        /// Its address.
        address: String,
    },
    /// A terminal was removed, by `by` (`None`: the oldest of too many
    /// exited ones).
    TerminalRemoved {
        /// Which terminal.
        terminal: TerminalId,
        /// Its address.
        address: String,
        /// Who removed it.
        by: Option<Person>,
    },
    /// A terminal is kept (`keep`), or no longer, by `by`.
    TerminalKept {
        /// Which terminal.
        terminal: TerminalId,
        /// Its address.
        address: String,
        /// Kept, or no longer.
        keep: bool,
        /// Who did it.
        by: Person,
    },
    /// `entries` earlier entries were dropped, to keep within the
    /// history's bounds: always the first entry left.
    Dropped {
        /// How many went.
        entries: u64,
    },
    /// The session ended; its history is kept 30 days.
    SessionEnded,
    /// Terminal `parent` started helper `terminal` with `yori run`, for
    /// `by`, its starter.
    HelperStarted {
        /// The helper.
        terminal: TerminalId,
        /// Its address.
        address: String,
        /// The terminal it is a helper of.
        parent: TerminalId,
        /// That one's address.
        parent_address: String,
        /// Whose it is.
        by: Person,
    },
    /// `by` typed into `terminal` as an agent does (`yori send`, `yori
    /// keys`), from terminal `from` when the call came from one. Never what was
    /// typed. One entry per caller, terminal and minute: while its minute is
    /// open, the same entry (its number) comes again with a higher count.
    TypedInto {
        /// Which terminal.
        terminal: TerminalId,
        /// Its address.
        address: String,
        /// Who typed.
        by: Person,
        /// The terminal the call came from, if one.
        from: Option<TerminalId>,
        /// That one's address.
        from_address: Option<String>,
        /// How many sends and keys: 1 or more.
        times: u64,
        /// When the last was (the first is the entry's `at`).
        last: u64,
    },
    /// `entries` earlier typing entries were dropped: a session keeps its
    /// newest 500, apart from its other entries.
    TypingDropped {
        /// How many went.
        entries: u64,
    },
    /// `by`, an Owner of the session, took `terminal` into a private
    /// session of their own, where it is `to` now.
    TakenPrivate {
        /// Which terminal.
        terminal: TerminalId,
        /// Its address here, then.
        address: String,
        /// Its address in its private session (`api-2/3`).
        to: String,
        /// Who took it.
        by: Person,
    },
    /// `by` passed their microphone into `terminal`, coalesced per 30 s window.
    MicUsed {
        /// Which terminal.
        terminal: TerminalId,
        /// Its address then.
        address: String,
        /// Who passed their microphone.
        by: Person,
        /// How many activations in the window.
        times: u64,
        /// When the last activation in the window happened (ms since 1970 UTC).
        last: u64,
    },
}

/// Some of a session's history: [`crate::Client::session_history`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HistoryPage {
    /// Its entries, oldest first.
    pub entries: Vec<HistoryEntry>,
    /// Older ones are kept: ask again with `before` the first's number.
    pub more: bool,
}

/// A session removed whose history its machine still keeps:
/// [`crate::Client::ended_sessions`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndedSession {
    /// Its id, which reads its history (as `#…`).
    pub id: SessionId,
    /// Its name.
    pub name: String,
    /// When it ended, in milliseconds since 1970: its history goes 30 days
    /// after.
    pub ended: u64,
    /// How many entries its history has.
    pub entries: u64,
}

/// News of the histories of a machine's sessions:
/// [`crate::Client::history_news`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryNews {
    /// Session `session` has a new entry, as it was recorded.
    Entry {
        /// Whose history.
        session: SessionId,
        /// The entry, boxed: news is passed around far more often than
        /// it is read.
        entry: Box<HistoryEntry>,
    },
    /// Entries may have been missed (the connection came back with a
    /// fresh snapshot): read what is shown again.
    ReadAgain,
}
