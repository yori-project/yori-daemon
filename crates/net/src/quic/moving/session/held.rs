//! One underlying connection of a session, on one path, and what it
//! needs kept for as long as it carries the session.

use super::super::super::{Slot, Via, Watching};
use crate::relay::dialed::DialHeard;

/// One underlying connection, on one path, and what it needs kept.
pub(in crate::quic) struct Underlying {
    pub conn: quinn::Connection,
    pub via: Via,
    pub held: Held,
}

/// What an underlying connection needs kept for as long as it carries
/// the session.
pub(in crate::quic) enum Held {
    /// The end that dialed it: its own endpoint, which its close goes out
    /// through, and, through a relay, its dial.
    Dialed { endpoint: quinn::Endpoint, dial: Option<DialHeard> },
    /// The end that accepted it: its place among this end's connections,
    /// once counted, and its task that probes when the connection's
    /// controller asks.
    Accepted { slot: Option<Slot>, _probing: Option<Watching> },
}

impl Held {
    pub(in crate::quic) fn dialed(endpoint: quinn::Endpoint, dial: Option<DialHeard>) -> Held {
        Held::Dialed { endpoint, dial }
    }

    pub(in crate::quic) fn accepted(slot: Option<Slot>, probing: Option<Watching>) -> Held {
        Held::Accepted { slot, _probing: probing }
    }

    pub(super) fn endpoint(&self) -> Option<&quinn::Endpoint> {
        match self {
            Held::Dialed { endpoint, .. } => Some(endpoint),
            Held::Accepted { .. } => None,
        }
    }

    pub(super) fn slot(&mut self) -> Option<&mut Option<Slot>> {
        match self {
            Held::Accepted { slot, .. } => Some(slot),
            Held::Dialed { .. } => None,
        }
    }
}
