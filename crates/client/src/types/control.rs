//! Control news: who drove, who drives now, and what moved control.

use super::Fingerprint;

/// Someone as control news names them: a person, by the
/// name and fingerprint of the window that acted.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Person {
    /// Their name, as the session's machine calls them.
    pub name: String,
    /// Their key's fingerprint; `None` on that machine's own socket.
    pub fingerprint: Option<Fingerprint>,
    /// It is this client's own person, as the daemon decides it.
    pub is_you: bool,
    /// It is this client's own device (this machine's own socket, or the
    /// same key), as the daemon decides it: said only of who ended or
    /// removed a terminal ([`Feature::CheckedEnd`](crate::Feature::CheckedEnd)), and only
    /// to this machine's owners and to a member about themselves.
    pub is_this_device: bool,
}

/// How control of a terminal moved, as its daemon tells
/// every watcher: [`Event::ControlMoved`](crate::Event::ControlMoved).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlMove {
    /// Who drove before (`None`: nobody).
    pub from: Option<Person>,
    /// Who drives now (`None`: nobody).
    pub to: Option<Person>,
    /// How.
    pub how: ControlHow,
}

/// What moved control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlHow {
    /// `to` took it: an owner taking from `from`, or anyone who may drive
    /// taking what nobody drove.
    Took,
    /// `by` handed it to `to`: the driver, or an owner who didn't drive.
    Handed {
        /// Who handed it over.
        by: Person,
    },
    /// `from` handed it back: to who drove before them, `to`, or nobody.
    HandedBack,
    /// `to`'s first key took it, nobody driving.
    FirstKey,
    /// `to` attached it while nobody drove.
    Attached,
    /// `from` stopped driving: nobody drives.
    Released,
    /// `from`'s last window stopped watching it: nobody drives.
    DriverLeft,
    /// `from` may no longer drive (their role lowered to viewer). Where an
    /// owner did it, `by_an_owner`; `by` names that owner only when their
    /// device is in the session, as its presence already names them: otherwise
    /// "an owner".
    Lowered {
        /// The owner who lowered them, when they are in the session.
        by: Option<Person>,
        /// An owner of the session's machine lowered them.
        by_an_owner: bool,
    },
    /// The program ended.
    Ended,
    /// `by`, an owner of its session, took it into a private session of
    /// their own ([`Feature::PrivateMove`](crate::Feature::PrivateMove)): nobody drives.
    TakenPrivate {
        /// Who took it.
        by: Person,
    },
}
