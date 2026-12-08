//! The sessions of a listener, by their tokens: what a move is for, and
//! whether any waits for its dialer to come back through the relay.

use super::frame::Token;
use super::session::Session;
use crate::key::PublicKey;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::watch;

/// The sessions of a listener, by their tokens: what a move is for.
#[derive(Default)]
pub(crate) struct Sessions(Mutex<HashMap<Token, Weak<Session>>>, Arc<watch::Sender<u64>>);

impl Sessions {
    pub(crate) fn keep(&self, session: &Arc<Session>) {
        session.tells_waiting_to(self.1.clone());
        let mut kept = self.0.lock().unwrap();
        kept.retain(|_, session| session.strong_count() > 0);
        kept.insert(session.token, Arc::downgrade(session));
        self.1.send_modify(|changes| *changes += 1);
    }

    /// Whether any session here waits for the end that dialed it to come
    /// back through the relay.
    pub(crate) fn any_waiting(&self) -> bool {
        self.0.lock().unwrap().values().filter_map(Weak::upgrade).any(|session| session.waits())
    }

    /// Each time a session here may have started or stopped waiting.
    pub(crate) fn waiting_changes(&self) -> watch::Receiver<u64> {
        self.1.subscribe()
    }

    /// Whether a session of `peer` lasts here that its daemon let go
    /// direct: what a move of that key may carry on.
    pub(crate) fn may_move(&self, peer: &PublicKey) -> bool {
        let kept = self.0.lock().unwrap();
        kept.values().filter_map(Weak::upgrade).any(|s| s.peer == *peer && s.is_admitted() && s.ended_now().is_none())
    }

    /// The session `token` names, while it lasts.
    pub(crate) fn find(&self, token: Token) -> Option<Arc<Session>> {
        self.0.lock().unwrap().get(&token).and_then(Weak::upgrade)
    }
}
