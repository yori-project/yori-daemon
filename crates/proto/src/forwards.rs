//! What a client and its own daemon say about forwards (capability
//! `"forward"`, major 1's alone): one of a machine's ports opened on this
//! device's loopback by this device's daemon, which carries each TCP
//! connection to it over a forward connection of its own
//! (docs/protocol.md, "Forwards"). Each is asked by an Owner of this
//! machine on its own socket, on channel 0.

use serde::{Deserialize, Serialize};

/// What a daemon is asked about forwards ([`crate::ClientMsg::Forwarding`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ForwardAsk {
    /// Forward `port` on `machine` (a name, key or fingerprint prefix, as
    /// `MachineRemove`), listening here at `local`, else at the same port
    /// when it is free here, else at one the system picks. Reply
    /// [`ForwardTold::Forwarded`] once it listens; one this daemon holds
    /// already is answered as it is, and refused if `local` names another
    /// port.
    Forward { id: u64, machine: String, port: u16, local: Option<u16> },
    /// Stop forwarding `port` on `machine`: it listens here no more, and
    /// its TCP connections end. Reply `Done`.
    StopForward { id: u64, machine: String, port: u16 },
    /// Every forward this daemon holds. Reply [`ForwardTold::Forwards`].
    Forwards { id: u64 },
}

impl ForwardAsk {
    /// The request's id.
    pub fn id(&self) -> u64 {
        match self {
            ForwardAsk::Forward { id, .. } | ForwardAsk::StopForward { id, .. } | ForwardAsk::Forwards { id } => *id,
        }
    }
}

/// What a daemon tells about forwards ([`crate::ServerMsg::Forwarding`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ForwardTold {
    /// The answer to [`ForwardAsk::Forward`]: the forward, listening,
    /// and, when it listens at another port than the machine's though no
    /// `local` was asked for, why (`port 3000 is taken here: …`). None for
    /// one held already.
    Forwarded { id: u64, forward: ForwardInfo, elsewhere: Option<String> },
    /// The answer to [`ForwardAsk::Forwards`].
    Forwards { id: u64, forwards: Vec<ForwardInfo> },
    /// On channel 0, with no id, to each Owner of this machine on its own
    /// socket whose hello lists `"forward"`: every forward this daemon
    /// holds, right after its `Welcome` and whenever one changes.
    Changed { forwards: Vec<ForwardInfo> },
}

impl ForwardTold {
    /// The id of the request it answers, if it answers one.
    pub fn id(&self) -> Option<u64> {
        match self {
            ForwardTold::Forwarded { id, .. } | ForwardTold::Forwards { id, .. } => Some(*id),
            ForwardTold::Changed { .. } => None,
        }
    }
}

/// One forward a daemon holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForwardInfo {
    /// The machine's name, as this home lists it.
    pub machine: String,
    /// The machine's key: what the forward is held by, whatever its name.
    pub key: [u8; 32],
    /// The port on the machine's loopback.
    pub port: u16,
    /// The port here it listens at, on `127.0.0.1` and `::1`.
    pub local: u16,
    /// Whether something listened at `port` on the machine when it last
    /// answered a TCP connection to it, as the answer came (when the
    /// forward was opened, before any).
    pub listening: bool,
}
