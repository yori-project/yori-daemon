//! Who is at one terminal, on its channel.

use crate::{Fingerprint, Role, shape};
use serde::{Deserialize, Serialize};

/// One terminal's presence, on its channel: its size, who
/// drives it, and every member of its session with whether they watch it
/// and whether they drive it. Sent on every change to any of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Presence {
    /// The session's members (those watching this terminal among them).
    pub members: Vec<Present>,
    /// The lead, if anyone drives this terminal (D26): the connection of
    /// the person who drives it whose size it follows. Every connection of
    /// that person watching it is marked `driving`.
    pub driver: Option<u64>,
    pub cols: u16,
    pub rows: u16,
}

impl Presence {
    pub fn member(&self, id: u64) -> Option<&Present> {
        self.members.iter().find(|m| m.id == id)
    }

    /// The members watching this terminal (its driver among them).
    pub fn watchers(&self) -> impl Iterator<Item = &Present> {
        self.members.iter().filter(|m| m.watching)
    }

    /// Whether member `id` is "you" to connection `me`: [`same_person`],
    /// by the roles this presence gives them.
    pub fn is_you(&self, me: u64, id: u64) -> bool {
        let owner = |id| self.member(id).is_some_and(|m| m.role == Role::Owner);
        same_person(me, owner(me), id, owner(id))
    }
}

/// Whether connection `them` (an Owner of the session or not: `owner`) is
/// the same person as connection `me` (an Owner of this machine, or not:
/// `me_owner`), as far as a client can tell (D26): the same connection,
/// or both Owners, since every Owner of a session is one of this machine's
/// owners (a member's grant never gives Owner) and its owners are one
/// person, whichever device or socket each window is on. A member's other
/// windows (their key) are matched by key, by the client.
///
/// An interim rule, in one place for the client crate (the app) and
/// `yori attach`: protocol 20 gives each `Present` a `you` from the daemon,
/// which decides who is one person, and this goes.
pub fn same_person(me: u64, me_owner: bool, them: u64, owner: bool) -> bool {
    me == them || (me_owner && owner)
}

/// A member of a session as one terminal's [`Presence`] shows them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Present {
    pub id: u64,
    pub name: String,
    /// As [`MemberInfo::fingerprint`](crate::MemberInfo::fingerprint).
    pub fingerprint: Option<Fingerprint>,
    pub role: Role,
    /// They have this terminal attached (on a channel): they watch it,
    /// and drive it if `driving`.
    pub watching: bool,
    /// They drive this terminal (and so watch it): they are of the person
    /// who drives it (D26), the lead or another of their connections.
    pub driving: bool,
    /// They look at this terminal now, as their client said (`Looking`): only
    /// while they watch it. A report, deciding nothing. Version 16.
    #[serde(default, skip_serializing_if = "shape::before_16", deserialize_with = "shape::since_16")]
    pub looking: bool,
    /// They ask this terminal's driver for control now:
    /// every watcher sees who asks. Per person, as `driving` (D26): every
    /// window of the asker's that watches it. Version 18.
    #[serde(default, skip_serializing_if = "shape::before_18", deserialize_with = "shape::since_18")]
    pub asking: bool,
    /// They are the receiving connection's own person (D26), as the
    /// daemon decides it: replaces a client's guess
    /// ([`same_person`]). Version 20.
    #[serde(default, skip_serializing_if = "shape::before_20", deserialize_with = "shape::since_20")]
    pub you: bool,
    /// The connection that asked, and its ask's place among those waiting
    /// on this terminal, 0 the first: the order the daemon
    /// keeps, so the driver's card is the first's. `None` on every other
    /// window of the asker, and for anyone not asking. Version 20.
    #[serde(default, skip_serializing_if = "shape::before_20", deserialize_with = "shape::since_20")]
    pub ask_order: Option<u32>,
}

/// A member of a session: one connection, with the role its grant gives
/// there. Listings show each as a [`MemberInfo`](crate::MemberInfo) (with what they watch
/// and drive across the session), a terminal's [`Presence`] as a
/// [`Present`] (whether they watch and drive that terminal).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub id: u64,
    pub name: String,
    /// As [`MemberInfo::fingerprint`](crate::MemberInfo::fingerprint).
    pub fingerprint: Option<Fingerprint>,
    pub role: Role,
}
