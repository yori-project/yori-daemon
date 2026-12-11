//! The removal news ([`crate::Client::removals`]): each terminal taken
//! off the list, told before the list that no longer has it, with who had
//! ended it as the list said before it went.

use super::Core;
use super::attachment::person;
use super::listing::{Listing, Took};
use crate::{Removal, SessionId, TerminalId};
use tokio::sync::broadcast;
use yori_proto::{self as proto, ServerMsg};

/// How many removals wait for a slow reader before it is told some
/// were missed.
const REMOVAL_NEWS: usize = 256;

/// Where the removal news goes.
pub(super) struct Removals(broadcast::Sender<Removal>);

impl Default for Removals {
    fn default() -> Removals {
        Removals(broadcast::channel(REMOVAL_NEWS).0)
    }
}

impl Core {
    /// The removal news ([`Core::removals`]).
    pub fn subscribe_removals(&self) -> broadcast::Receiver<Removal> {
        self.removals.0.subscribe()
    }
}

/// What `msg` would tell as removal news, read from `listing` before it
/// is applied: a terminal's removal, with who had ended it; or, for a
/// fresh snapshot after an earlier listing, that some may have gone
/// untold.
pub(super) fn removal_in(listing: &Option<Listing>, msg: &ServerMsg) -> Option<Removal> {
    let (session, terminal, by) = match msg {
        ServerMsg::Event { change: proto::Change::TerminalRemoved { session, terminal, by }, .. } => {
            (session, terminal, by)
        }
        ServerMsg::Snapshot { .. } if listing.is_some() => return Some(Removal::Missed),
        _ => return None,
    };
    let listed = listing.as_ref()?.sessions.iter().find(|s| s.id == *session)?;
    let ended_by = match &listed.terminals.iter().find(|t| t.id == *terminal)?.state {
        proto::TerminalState::Exited { ended_by, .. } => ended_by.clone().map(person),
        _ => None,
    };
    Some(Removal::Removed {
        session: SessionId::new(proto::id_address(*session)),
        terminal: TerminalId::new(proto::id_address(*terminal)),
        by: by.clone().map(person),
        ended_by,
    })
}

/// Tell `removal` ([`removal_in`]), once the listing took it.
pub(super) fn tell(core: &Core, removal: Option<Removal>, took: &Took) {
    if let Some(removal) = removal.filter(|_| *took == Took::Changed) {
        // Nobody reading is no one to tell.
        let _ = core.removals.0.send(removal);
    }
}
