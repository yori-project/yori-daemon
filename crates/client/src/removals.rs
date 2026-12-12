//! Terminals taken off the list, as their daemon tells it: who removed
//! each, and who had ended it ([`Client::removals`]).

use crate::{Client, Person, Runtime, SessionId, TerminalId};
use std::sync::Arc;
use tokio::sync::broadcast;

/// A terminal taken off the list: [`Client::removals`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removal {
    /// It was removed.
    Removed {
        /// The session it was in.
        session: SessionId,
        /// Which terminal.
        terminal: TerminalId,
        /// Who removed it: `None` when its daemon did, or from a daemon
        /// before [`Feature::CheckedEnd`](crate::Feature::CheckedEnd).
        by: Option<Person>,
        /// Who had ended its program, as the list said before it went.
        ended_by: Option<Person>,
    },
    /// Some may have gone untold: this reader fell behind, or the list was
    /// read afresh (only absence says what went meanwhile).
    Missed,
}

impl Client {
    /// Each terminal taken off the list, told before the list that no
    /// longer has it. Nothing is polled. A daemon before
    /// [`Feature::CheckedEnd`](crate::Feature::CheckedEnd) tells a
    /// session's last terminal going only as the session going, so that
    /// removal is never told here: the session leaves the list instead.
    pub fn removals(&self) -> RemovalList {
        RemovalList { news: self.core.subscribe_removals(), _runtime: self.runtime.clone() }
    }
}

/// Terminals taken off the list, as they go: [`Client::removals`].
pub struct RemovalList {
    news: broadcast::Receiver<Removal>,
    _runtime: Arc<Runtime>,
}

impl RemovalList {
    /// The next removal; [`Removal::Missed`] too when this reader fell
    /// so far behind that some were lost to it. `None` once the client
    /// has shut down.
    pub async fn next(&mut self) -> Option<Removal> {
        match self.news.recv().await {
            Ok(removal) => Some(removal),
            Err(broadcast::error::RecvError::Lagged(_)) => Some(Removal::Missed),
            Err(broadcast::error::RecvError::Closed) => None,
        }
    }

    /// The next removal if one is waiting, without waiting for it.
    pub fn try_next(&mut self) -> Option<Removal> {
        match self.news.try_recv() {
            Ok(removal) => Some(removal),
            Err(broadcast::error::TryRecvError::Lagged(_)) => Some(Removal::Missed),
            Err(_) => None,
        }
    }
}
