//! Whether a client is connected to its machine's daemon now:
//! [`Client::connection`]. It tells a caller its connection was lost and
//! made again, for this machine's own daemon too (a restart, a hand-over,
//! a stop and a start), whose machine state stays local throughout. The
//! client makes every connection again by itself; this says when, from
//! that, never from a timer.

use super::Core;
use crate::{Client, Runtime};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::watch;

/// A client's connection to its machine's daemon: [`Client::connection`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connection {
    /// None now: not made yet, or lost, and being made again by the client
    /// itself.
    Lost,
    /// Connected and serving requests. A caller that sees a higher `nth`
    /// than it last saw knows the connection was made again, even if it
    /// never saw it lost.
    Serving {
        /// Which of this client's connections it is: 1 the first.
        nth: u64,
    },
}

impl Client {
    /// This client's connection to its machine's daemon, now and as it
    /// changes: lost, and serving again once a new one is made.
    pub fn connection(&self) -> ConnectionTold {
        ConnectionTold { told: self.core.connection.subscribe(), _runtime: self.runtime.clone() }
    }
}

/// A client's connection to its machine's daemon: [`Client::connection`].
pub struct ConnectionTold {
    told: watch::Receiver<Connections>,
    _runtime: Arc<Runtime>,
}

impl ConnectionTold {
    /// As it is now.
    pub fn now(&self) -> Connection {
        self.told.borrow().now()
    }

    /// The connection once it has changed (the latest, if it changed
    /// several times meanwhile); `None` once the client has shut down.
    pub async fn next(&mut self) -> Option<Connection> {
        self.told.changed().await.ok()?;
        Some(self.told.borrow_and_update().now())
    }
}

/// What a client keeps of its connections: how many it has made, and
/// whether the last is serving.
#[derive(Debug, Default)]
pub(super) struct Connections {
    made: u64,
    serving: bool,
}

impl Connections {
    pub(super) fn now(&self) -> Connection {
        match self.serving {
            true => Connection::Serving { nth: self.made },
            false => Connection::Lost,
        }
    }
}

impl Core {
    /// A new connection is the client's, its listing published: serving,
    /// unless the client is closed for good. Closed is read under the
    /// watch's lock, which [`Core::close_now`] takes after setting it: a
    /// close on another thread either is seen here or says lost after this.
    pub(super) fn now_serving(&self) {
        self.connection.send_if_modified(|c| {
            if self.closed.load(Ordering::Acquire) {
                return false;
            }
            c.made += 1;
            c.serving = true;
            true
        });
    }

    /// The connection that was the client's has ended: none now.
    pub(super) fn connection_lost(&self) {
        self.connection.send_if_modified(|c| std::mem::replace(&mut c.serving, false));
    }
}
