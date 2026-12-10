//! Sharing a session: invites and their key codes,
//! joining with one, and who may connect to this machine. The client's own
//! types, as everywhere in this crate: nothing of `yori-proto` or
//! `yori-net` shows.

use crate::{Fingerprint, GivenSession, Role, SessionId, TerminalId};
use std::fmt;
use std::time::SystemTime;

/// Which invite, on its machine. Opaque; shown as `#` and 16 hex digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InviteId(pub(crate) u64);

impl fmt::Display for InviteId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:016x}", self.0)
    }
}

/// Which join with an invite, while it is asked about. Opaque.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JoinId(pub(crate) u64);

#[cfg(feature = "test-hooks")]
impl JoinId {
    /// Tests only: a join's id, for an [`InviteEvent`] a test makes itself.
    pub fn for_tests(id: u64) -> JoinId {
        JoinId(id)
    }
}

#[cfg(feature = "test-hooks")]
impl InviteId {
    /// Tests only: an invite's id, for an [`Invite`] a test lists itself.
    pub fn for_tests(id: u64) -> InviteId {
        InviteId(id)
    }
}

/// A live invite: never its key code, which the daemon
/// doesn't keep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invite {
    /// Which invite.
    pub id: InviteId,
    /// The session it is to.
    pub session: SessionId,
    /// The session's name, while it has terminals.
    pub session_name: Option<String>,
    /// What it grants: [`Role::Viewer`] or [`Role::Editor`].
    pub role: Role,
    /// When its key code stops working: as its machine counts the time
    /// left, whatever this machine's clock says; from a
    /// daemon before protocol 20, by that machine's clock.
    pub expires: SystemTime,
    /// Joins left (one).
    pub uses: u32,
    /// Someone waits to confirm joins with it: without, nobody can join.
    pub waiting: bool,
    /// For someone outside its machine's networks: the
    /// `y1:` address they join at, as its machine wrote it. `None` for an
    /// invite for its machine's networks.
    pub anywhere: Option<String>,
}

/// Where someone joins an invite from ([`crate::Client::invite`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum JoinFrom {
    /// A network the machine is on: it is found there, or dialed by name.
    #[default]
    Networks,
    /// Anywhere: the machine waits at its home relay while the invite
    /// lives, and the invite carries its `y1:` address
    /// ([`Invite::anywhere`]). Refused by a machine that uses no relay.
    Anywhere,
}

/// How an invite came to let nobody in any more: the
/// daemon's value, for the app to word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InviteEnd {
    /// It was used: `by` joined.
    Used {
        /// Who joined, as the machine calls them.
        by: String,
    },
    /// Its time ran out.
    Expired,
    /// An owner took it away.
    Revoked,
    /// Three joins with it failed.
    Failed,
    /// Its session ended.
    SessionEnded,
    /// The connection to the daemon ended: nobody here waits on it now
    /// (it is still live there until it expires).
    Disconnected,
    /// In the daemon's words, where it gave no value: waiting on it
    /// again was refused.
    Said(String),
}

/// What happens to an invite this client waits on ([`crate::Invitation`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InviteEvent {
    /// Someone wants to join: their name (as they offer it) and their key's
    /// fingerprint, and the six digits their screen shows if no machine is
    /// in the middle. Show them and ask; answer with
    /// [`crate::Invitation::confirm`]. Nobody comes in unasked.
    JoinRequest {
        /// Which join, to confirm.
        join: JoinId,
        /// The name they offer: a label.
        name: String,
        /// Their key's fingerprint.
        fingerprint: Fingerprint,
        /// The six digits to compare with their screen.
        code: String,
        /// Their whole device key, which the machine proved: what this client
        /// adds to the session's chat once they are let in. `None` from a
        /// daemon before chat.
        key: Option<[u8; 32]>,
    },
    /// They were let in.
    Joined {
        /// Which join.
        join: JoinId,
    },
    /// They weren't, and why. Nothing was recorded.
    NotLetIn {
        /// Which join.
        join: JoinId,
        /// Why not.
        why: String,
    },
    /// The invite lets nobody in any more, and how. Nothing more comes.
    Ended(InviteEnd),
    /// Something to show while waiting: connections were turned away
    /// before they said what they were for, so someone joining may have to
    /// try again (a port kept busy shows).
    Notice(String),
}

/// Who may connect to this machine (`yori trust ls`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trusted {
    /// Owners of this machine: its owner's own devices.
    pub devices: Vec<TrustedDevice>,
    /// Members: roles in some sessions.
    pub members: Vec<TrustedMember>,
}

/// A device that is an owner of this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedDevice {
    /// Its name here: a label.
    pub name: String,
    /// Its key's fingerprint.
    pub fingerprint: Fingerprint,
    /// Paired with a code, rather than added here (`yori trust add`).
    pub paired: bool,
    /// When it was trusted.
    pub since: SystemTime,
    /// When it last connected, if it has.
    pub last_seen: Option<SystemTime>,
}

/// A member: someone who joined sessions here with a key code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedMember {
    /// Their name here: a label.
    pub name: String,
    /// Their key's fingerprint.
    pub fingerprint: Fingerprint,
    /// When they first joined.
    pub since: SystemTime,
    /// Their role in each session.
    pub sessions: Vec<GivenSession>,
}

/// What stopping trusting someone ends (or ended): who, which sessions,
/// how many connections close, and what they watch and drive now
/// ([`crate::Client::untrust_preview`], for "nothing destructive without
/// saying so").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Untrusting {
    /// Their name here.
    pub name: String,
    /// Their key's fingerprint.
    pub fingerprint: Fingerprint,
    /// Nothing is left of them here.
    pub entirely: bool,
    /// The sessions they lose, by name.
    pub sessions: Vec<String>,
    /// Their connections that close.
    pub disconnected: u32,
    /// The terminals they stop watching, by address.
    pub watching: Vec<TerminalId>,
    /// The terminals they stop driving, by address.
    pub driving: Vec<TerminalId>,
    /// Exactly whom it names: [`crate::Client::untrust`] takes this key away.
    pub(crate) key: [u8; 32],
    pub(crate) session: Option<String>,
}

/// What joining with a key code gave ([`crate::Joining::confirm`]): the
/// machine, now in this home's machines, and the session there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Joined {
    /// The machine, as this home dials it from now on: reach it with
    /// [`crate::Client::connect_to`] and its name.
    pub machine: crate::Machine,
    /// The session joined, by its id there.
    pub session: SessionId,
    /// Its name there.
    pub session_name: String,
    /// The role there.
    pub role: Role,
}
