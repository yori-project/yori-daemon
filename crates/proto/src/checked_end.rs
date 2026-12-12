//! A checked end: whom it counts as on a terminal, and how it names them.

use crate::Fingerprint;
use serde::{Deserialize, Serialize};

/// The most people a checked end names: a terminal never has more
/// watchers worth asking about, and a message naming more is refused.
pub const MAX_OTHERS: usize = 256;

/// How a checked end names someone on a terminal: another person, as the
/// daemon counts people (D26), or one connection. The listing gives each
/// member's ([`MemberInfo::counted_as`](crate::MemberInfo::counted_as)),
/// so a client never works it out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PersonId {
    /// This machine's owners: one person, every connection of theirs but
    /// the asker's own.
    Owners,
    /// A member, by their key's fingerprint.
    Member(Fingerprint),
    /// One connection, by its member id: each of the asker's own other
    /// connections, and a connection that proved no key and isn't an
    /// owner's.
    Connection(u64),
}

/// Someone on a terminal as a checked end names them, and what to call
/// them: the owners by this machine's name; a member by the name the
/// listing gives them; a connection by its device's name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watcher {
    pub id: PersonId,
    pub name: String,
}
