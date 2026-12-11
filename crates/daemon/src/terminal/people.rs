//! The people around a terminal: the person who drives as D26 counts
//! people, who a member is, who started it, a watcher and what their role
//! lets them do now, and a connection's proven key.

use crate::grant::{Ender, Grant};
use std::sync::Arc;
use yori_proto::{Fingerprint, Role};

/// Who drives, as D26 counts people: one person, however many connections
/// they have. A connection's person comes from its grant and the key its
/// transport proved, never from anything it says (D3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Person {
    /// This machine's owners: its own socket and every key it trusts as a
    /// device (the grant [`Grant::Machine`]). One person, whose every
    /// window types.
    Owner,
    /// A member, by the key their connection proved: another device of a
    /// member is another person until accounts say otherwise (M8).
    Key([u8; 32]),
    /// A connection that proved no key and isn't the machine's owners': a
    /// person of its own. Never made today ([`crate::Daemon::serve`] gives
    /// every grant but the machine's a key of its own, so the scenario
    /// harness's members and tests are [`Person::Key`]); kept so such a
    /// connection could never count as anyone else.
    Connection(u64),
}

/// Who started a terminal, as its listing names them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartedBy {
    /// The name they were known by here when they started it.
    pub name: String,
    /// Their key's, if they proved one.
    pub fingerprint: Option<Fingerprint>,
    /// The person they are (D26): who is told it is them.
    pub person: Person,
}

impl StartedBy {
    /// As the session history and the event log keep them: by their name
    /// and key's fingerprint, and `you` for the machine's owners (as a
    /// connection of theirs is told it), until a receiver is told its own.
    pub fn as_logged(&self) -> yori_proto::Person {
        yori_proto::Person {
            name: self.name.clone(),
            fingerprint: self.fingerprint,
            you: self.person == Person::Owner,
            this_device: false,
        }
    }
}

/// Who ended a terminal's program: as the daemon keeps them, and as the
/// listing shows them, with `you` saying they are this machine's owners
/// until each receiver is told its own (`events`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndedBy {
    pub ender: Ender,
    pub shown: yori_proto::Person,
}

/// Who a member is: their name, their key's fingerprint (none on this
/// machine's own socket), and the role their grant gives them in the
/// session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    pub name: String,
    pub fingerprint: Option<Fingerprint>,
    pub role: Role,
    /// The person their connection is (D26).
    pub person: Person,
}

impl Who {
    /// As the protocol names them to a connection of person `me`.
    pub fn told(&self, me: Person) -> yori_proto::Person {
        yori_proto::Person {
            name: self.name.clone(),
            fingerprint: self.fingerprint,
            you: self.person == me,
            this_device: false,
        }
    }
}

/// A member watching a terminal, with their window size on it.
#[derive(Clone)]
pub(super) struct Watcher {
    pub(super) who: Who,
    /// The person their connection is (D26).
    pub(super) person: Person,
    /// The key their connection proved, if it proved one.
    pub(super) keyed: Option<Keyed>,
    pub(super) cols: u16,
    pub(super) rows: u16,
}

impl Watcher {
    /// They may drive terminals of `session` now: by the role their
    /// session last gave them and, for a keyed connection, by its grant
    /// this moment, so a key lowered or taken out of the session meanwhile
    /// never drives.
    pub(super) fn may_drive(&self, session: u64) -> bool {
        let granted = self.keyed.as_ref().is_none_or(|k| k.grant.role_in(session).is_some_and(|r| r.can_drive()));
        self.who.role.can_drive() && granted
    }

    /// They may start driving it by themselves now (attaching, or typing,
    /// while nobody drives it, or typing from another window of the person
    /// who drives it, which then leads): they may drive, and the daemon
    /// isn't closing their connection nor changing what their key is
    /// trusted with, so a key being taken
    /// away never drives, even for a moment.
    pub(super) fn may_start_driving(&self, session: u64) -> bool {
        self.may_type(session) && self.keyed.as_ref().is_none_or(|k| !(k.changing)())
    }

    /// Their keys reach the program now, the lead of the person who drives
    /// it: they may drive, by their grant this moment, and the daemon
    /// isn't closing their connection. (A change to what their key is
    /// trusted with that leaves them driving doesn't drop the lead's keys
    /// meanwhile: one that lowers them changes their grant first.)
    pub(super) fn may_type(&self, session: u64) -> bool {
        self.may_drive(session) && self.keyed.as_ref().is_none_or(|k| !(k.closing)())
    }
}

/// Who a connection that proved a device key is: the key itself (never
/// its fingerprint, which is only a label), its grant (read as it is
/// whenever it would drive), whether the daemon is closing it, and
/// whether it is changing what its key is trusted with.
#[derive(Clone)]
pub struct Keyed {
    pub key: [u8; 32],
    pub grant: Grant,
    /// The daemon is closing it.
    pub closing: Arc<dyn Fn() -> bool + Send + Sync>,
    /// The daemon is changing what its key is trusted with (taking it
    /// away, lowering it or giving it more).
    pub changing: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl std::fmt::Debug for Keyed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Keyed").finish_non_exhaustive()
    }
}
