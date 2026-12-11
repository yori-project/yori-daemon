//! A checked end: whom it counts as on a terminal, what it calls them,
//! and how it settled.

use super::{Fingerprint, MemberId};

/// How a checked end names someone on a terminal, as its daemon counts
/// people: this machine's owners as one person; a member by their key;
/// each of this client's own other connections (and a connection that is
/// nobody else) by itself. Taken from the listing
/// ([`Member::counted_as`](crate::Member::counted_as)), never worked out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PersonId {
    /// The session's machine's owners.
    Owners,
    /// A member, by their key's fingerprint.
    Member(Fingerprint),
    /// One connection, by its member id.
    Connection(MemberId),
}

/// Someone on a terminal as a checked end names them, and what to call
/// them: the owners by their machine's name, a member by their name, a
/// connection by its device's name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Watcher {
    /// Whom a checked end counts.
    pub id: PersonId,
    /// What to call them.
    pub name: String,
}

/// How [`crate::Client::end_checked`] settled: each as its daemon decided
/// it, none in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckedEnd {
    /// Its program ended: the session list already says so (exited, lost
    /// or gone), as after [`crate::Client::end`].
    Ended,
    /// Someone on it wasn't named, so nothing ended: everyone on it, as
    /// [`Terminal::others`](crate::Terminal::others) names them. The session
    /// list already has them all.
    Watched(Vec<Watcher>),
    /// Its program had already ended.
    AlreadyEnded,
    /// No terminal there that this client may see.
    NotFound,
    /// This client may not end it: a Viewer, or an Editor who didn't
    /// start it.
    NotAllowed,
    /// Its machine can't tell its program now (its holder isn't
    /// answering, or the daemon is restarting): nothing ended.
    Unreachable,
    /// Its daemon can't check an end ([`Feature::CheckedEnd`](crate::Feature::CheckedEnd)):
    /// nothing was sent.
    NotChecked,
}
