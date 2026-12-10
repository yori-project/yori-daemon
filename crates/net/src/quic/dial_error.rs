//! Why a dial got no connection, and what each address tried did.

use super::Connection;
use super::answered::{BUSY_NOW, NO_ANSWER};
use crate::relay::ConnectFailed;

/// Why a dial got no connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialError {
    /// Nothing answered at any address as Yori: each dial timed out, or
    /// its machine said nothing listens there, and one at least timed
    /// out. It is off, asleep, out of reach or not running Yori, not
    /// refusing. What each did.
    NoAnswer(String),
    /// At every address, the machine said nothing listens there (ICMP
    /// "port unreachable"): it is up, and
    /// no daemon is. As little an error as [`DialError::NoAnswer`], and
    /// more than it says: what bears out the same word said of an open
    /// connection ([`Path::said_not_listening`](super::Path::said_not_listening)). What each did.
    NotListening(String),
    /// No address gave a connection, none failed for a reason of its own,
    /// and one at least said the machine takes no connection now: it has
    /// as many handshakes as it takes, or its daemon has let go of the
    /// network and not yet gone. Dialing again later may work. What each
    /// did.
    Busy(String),
    /// No address gave a connection, each for a reason of its own (or it
    /// has none): what each did.
    Unreachable(String),
    /// No address gave a connection: one at least for a reason of its
    /// own, and one at least because nothing takes a connection there
    /// now (silence, "nothing listens there", or a daemon that takes
    /// none). An error to say, as [`DialError::Unreachable`] is; but
    /// where a daemon is known to be restarting, what its address did is
    /// what a restart does, whatever an address that never worked says
    /// beside it. What each did.
    Partly(String),
    /// An address answered with another key, and none with the right one.
    WrongKey(String),
    /// Its machine shares no protocol major with this one (the handshake
    /// settled on `yori-majors`): in words, naming the machine to update.
    NoMajorShared(String),
    /// It went through a relay alone, and the relay wasn't reached: in
    /// words, and why, as a case.
    RelayUnreached { why: String, failed: ConnectFailed },
}

impl std::fmt::Display for DialError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DialError::NoAnswer(why)
            | DialError::NotListening(why)
            | DialError::Busy(why)
            | DialError::Unreachable(why)
            | DialError::Partly(why)
            | DialError::WrongKey(why)
            | DialError::NoMajorShared(why)
            | DialError::RelayUnreached { why, .. } => f.write_str(why),
        }
    }
}

impl std::error::Error for DialError {}

impl DialError {
    /// This error of a dial named "the machine" at `addresses`: every
    /// other error says the addresses beside that name, but one for
    /// sharing no major names only the machine, so it is said at them.
    pub fn at(self, addresses: &str) -> DialError {
        match self {
            DialError::NoMajorShared(why) => {
                DialError::NoMajorShared(format!("can't reach the machine at {addresses}: {why}"))
            }
            other => other,
        }
    }
}

/// One address tried.
pub(super) enum Tried {
    Connected(Connection),
    /// It answered with another key.
    Other(String),
    /// It failed, in words, and how.
    Failed {
        why: String,
        how: How,
    },
    /// The relay it went through wasn't reached, and why.
    RelayUnreached(ConnectFailed),
}

/// How one address failed to give a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum How {
    /// Nothing answered at all.
    Silent,
    /// Its machine said nothing listens there.
    NotListening,
    /// A daemon there takes no connection now.
    Busy,
    /// Anything else: a reason of its own, to be said.
    Other,
}

impl How {
    /// What a handshake that failed saying `why` was.
    pub(super) fn of(why: &str) -> How {
        match why {
            NO_ANSWER => How::Silent,
            NOT_LISTENING => How::NotListening,
            BUSY_NOW => How::Busy,
            _ => How::Other,
        }
    }
}

/// A handshake whose machine said nothing listens on the port dialed
/// (ICMP "port unreachable"), in words.
pub(super) const NOT_LISTENING: &str = "nothing listens there";
