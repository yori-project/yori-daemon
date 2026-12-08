//! Pairing with another machine: how to pair, the code to compare, who
//! the other machine is, and what happens.

use super::Fingerprint;
use std::fmt;

/// How to pair with another machine ([`crate::Client::pair`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PairWith {
    /// Its key, as `yori key` prints it there (a pasted device key): any
    /// other key at the address is refused.
    pub key: Option<String>,
    /// The fingerprint it announced itself with nearby ([`Nearby`](crate::Nearby)): a key
    /// without it is refused before anything of pairing is said.
    pub fingerprint: Option<Fingerprint>,
    /// Both ways: each machine lets the other in as an owner.
    pub both: bool,
    /// What to call it here (what it calls itself otherwise).
    pub name: Option<String>,
}

/// A pairing's six-digit code, to compare with the other screen's. Its
/// `Debug` prints `[secret]`: it is shown to the person, never logged.
#[derive(Clone, PartialEq, Eq)]
pub struct Code(pub(crate) String);

impl Code {
    /// The code of six digits `digits` (what a test or another screen
    /// shows), or `None` if it isn't one.
    pub fn from_digits(digits: &str) -> Option<Code> {
        (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_digit())).then(|| Code(digits.to_string()))
    }

    /// As the screens show it: `482 · 913`.
    pub fn shown(&self) -> String {
        match self.0.len() {
            6 => format!("{} · {}", &self.0[..3], &self.0[3..]),
            _ => self.0.clone(),
        }
    }
}

impl fmt::Debug for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Code([secret])")
    }
}

/// The other machine in a pairing, as it says it is (its key as TLS
/// proved it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairPeer {
    /// What it calls itself: a label.
    pub name: String,
    /// The user it runs as: a label.
    pub user: String,
    /// Its device key's fingerprint.
    pub fingerprint: Fingerprint,
    /// Its whole device key, which the transport proved: who is let in
    /// to this home's chats once it is paired.
    pub key: [u8; 32],
    /// Where it was dialed, or dialed in from.
    pub address: String,
}

/// What happens in a pairing ([`crate::Pairing::next`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairingEvent {
    /// The code to compare, and who the other machine is: answer with
    /// [`crate::Pairing::confirm`]. `both`: each will be an owner of the other.
    Code {
        /// The other machine.
        peer: PairPeer,
        /// Both ways.
        both: bool,
        /// The code.
        code: Code,
    },
    /// The other side's person said yes.
    PeerConfirmed,
    /// Paired: the other machine, as it is called here now.
    Paired {
        /// Its name here.
        name: String,
        /// Its fingerprint.
        fingerprint: Fingerprint,
        /// The device that let this machine in there, as the other side
        /// named it (its daemon kept it already); none from a side that
        /// named none.
        let_in_by: Option<[u8; 32]>,
    },
    /// This attempt ended unpaired, and why: nothing was recorded. A
    /// window stays open for the next.
    Refused(String),
    /// Nothing more comes, and why (a window closed: one pairing done, its
    /// time up, three attempts failed).
    Closed(String),
    /// A window's other news, which ends no attempt shown: one turned away,
    /// or one that ended before its code.
    Notice(String),
}
