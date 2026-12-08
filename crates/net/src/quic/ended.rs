//! How a connection ended, as the other end or the transport said, and
//! what each of this crate's close codes means.

use super::{BROKEN, BUSY, REFUSED, RESTARTING};

/// The close code of a move that carries on no session here (protocol 38): no
/// session of its key that may move lasts here, or none its token names.
/// Answered whatever the key, at the admission check before anything is read:
/// it tells a stranger no more than [`REFUSED`] did, and a key that is trusted
/// (or whose trust was just revoked) that the session it would carry on is
/// gone, so it connects again.
pub(crate) const NO_SUCH_SESSION: u32 = 5;

/// How a connection ended, as the peer or the transport said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ended {
    /// The other machine refused it, saying why: dialing again won't help
    /// (it doesn't trust this key).
    Refused(String),
    /// The other machine turned it away for now, saying why (it has as
    /// many connections as it takes): dialing again later may work.
    Busy(String),
    /// Nothing was heard from it for the idle timeout.
    TimedOut,
    /// Its holder ended it because nothing listens on its machine's port
    /// any more: the machine said so (ICMP "port unreachable",
    /// [`Path::said_not_listening`]) and a fresh dial bore it out
    /// ([`Path::end_not_running`]). The machine is up and its daemon
    /// isn't running. Only a dialer hears the machine say so, and only
    /// where the OS passes it on (Linux); elsewhere, and when the network
    /// is cut, nothing comes back and it is [`Ended::TimedOut`] as before.
    NotRunning,
    /// The other machine's daemon closed it to restart (a handover or a
    /// restart in place): another listens there in a moment, so dialing
    /// again works, and a dial refused meanwhile ("nothing listens
    /// there") says nothing about the machine.
    Restarting,
    /// A move the other machine had no session for ([`NO_SUCH_SESSION`]):
    /// the session it carried on is gone there (its daemon restarted, it
    /// idled out), so a fresh connection is the way back.
    NoSuchSession,
    /// Closed, by either side, with nothing to say.
    Closed,
    /// Anything else, as the transport put it.
    Lost(String),
}

impl Ended {
    /// `not_running`: this end closed it because nothing listens at its
    /// machine any more, before anything else here closed it
    /// ([`Ending`]).
    pub(super) fn of(e: &quinn::ConnectionError, not_running: bool) -> Ended {
        match e {
            quinn::ConnectionError::LocallyClosed if not_running => Ended::NotRunning,
            quinn::ConnectionError::ApplicationClosed(close) => Ended::closed_with(close),
            quinn::ConnectionError::LocallyClosed => Ended::Closed,
            quinn::ConnectionError::TimedOut => Ended::TimedOut,
            // A transport close carries the other end's reason in it.
            other => Ended::Lost(crate::name::peer_text(&other.to_string())),
        }
    }

    /// What the other end's close with a code of ours says.
    fn closed_with(close: &quinn::ApplicationClose) -> Ended {
        let reason = || crate::name::peer_text(&String::from_utf8_lossy(&close.reason));
        match u32::try_from(close.error_code.into_inner()) {
            Ok(REFUSED) => Ended::Refused(reason()),
            Ok(BUSY) => Ended::Busy(reason()),
            Ok(RESTARTING) => Ended::Restarting,
            Ok(BROKEN) => Ended::Lost(reason()),
            Ok(NO_SUCH_SESSION) => Ended::NoSuchSession,
            _ => Ended::Closed,
        }
    }
}

impl std::fmt::Display for Ended {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Ended::Refused(why) | Ended::Busy(why) => f.write_str(why),
            Ended::TimedOut => f.write_str("nothing was heard from it for the idle timeout"),
            Ended::NotRunning => f.write_str("nothing listens there any more: its daemon isn't running"),
            Ended::Restarting => f.write_str("its daemon is restarting"),
            Ended::NoSuchSession => f.write_str("the session is gone at the other machine"),
            Ended::Closed => f.write_str("the connection was closed"),
            Ended::Lost(why) => write!(f, "the connection was lost ({why})"),
        }
    }
}
