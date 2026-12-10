//! How serving a connection ended: why the daemon hung up on it, and for
//! a network connection cut off, whether its last message went out to be
//! delivered before its close (#231).

use crate::Daemon;
use crate::access::Closing;
use anyhow::Result;
use yori_proto as proto;

/// How serving a connection ended ([`crate::Daemon::serve_to_its_end`]).
pub(crate) struct Served<R> {
    /// What ended it, as [`crate::Daemon::serve_admitted`] says.
    pub ended: Result<()>,
    /// A network connection the daemon cut off.
    pub cut_off: Option<CutOff>,
    /// What it was read from, nothing read since it ended: kept until the
    /// connection is closed, so its client is never told the daemon stopped
    /// reading (and ends the connection at its next write) while its last
    /// message is still on its way (#231).
    pub reader: Option<proto::Reader<R>>,
}

/// Why the daemon hangs up on a connection ([`crate::Conn`]'s `hangup`).
#[derive(Clone, Debug)]
pub(crate) enum Hangup {
    /// Its key is let in here no more, and why: its last message says so
    /// (`LetInNoMore`), and over the network its close too ([`CutOff`]).
    CutOff(String),
    /// Let in still, it didn't take in time what it was owed (a session
    /// taken from it): ended saying nothing of the kind, so its client
    /// dials again and is let in (#231).
    Unflushed,
}

/// A network connection the daemon cut off or refused at its hello, its
/// key let in no more: why, as its last message on its stream said
/// (`LetInNoMore`, a refusal), and whether that message went out, to be
/// delivered before its close.
pub(crate) struct CutOff {
    pub why: String,
    pub last_message: LastMessage,
}

/// A network connection of daemon `d` hung up on as `hangup` says, as its
/// serving ends: cut off, if its key is let in no more ([`CutOff`]), its
/// last message `handed_on` to its transport or not.
pub(crate) fn cut_off(d: &Daemon, hangup: Option<Hangup>, network: bool, handed_on: bool) -> Option<CutOff> {
    let Some(Hangup::CutOff(why)) = hangup.filter(|_| network) else { return None };
    Some(CutOff::new(d, why, handed_on))
}

impl CutOff {
    /// A connection of daemon `d` cut off for `why`, whose last message was
    /// `handed_on` to its transport whole, or not.
    pub(crate) fn new(d: &Daemon, why: String, handed_on: bool) -> CutOff {
        let last_message = match handed_on {
            true => LastMessage::HandedOn { _listening: Closing::begin(d) },
            false => LastMessage::NeverSent,
        };
        CutOff { why, last_message }
    }
}

/// Whether a connection cut off had its last message handed to its
/// transport whole, everything queued before it too.
pub(crate) enum LastMessage {
    /// On its way: it is waited for, for at most the idle timeout. While
    /// it is, the daemon listens as it was, at its addresses and at its
    /// relay, since the close may go through either: a change to either
    /// waits for it (#245). Held from before the connection says it ended,
    /// so the change to the trust store that cut it off never lets either
    /// go in between.
    HandedOn { _listening: Closing },
    /// Never sent (its `Welcome` never went out, or it took nothing it was
    /// sent in time): nothing is on its way to wait for.
    NeverSent,
}
