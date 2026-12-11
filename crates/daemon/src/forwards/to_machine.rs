//! The forward connection a machine is reached on: dialed when a TCP
//! connection first needs it, shared by every forward to that machine,
//! and dialed again by the next TCP connection once it has ended.

use std::sync::Arc;
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};
use yori_net::quic::Connection;
use yori_net::quic::forward::STREAMS;

/// One machine's forward connection, and room for the TCP connections it
/// carries.
pub(super) struct ToMachine {
    connection: Mutex<Option<Arc<Connection>>>,
    /// One permit for each TCP connection it carries: a TCP connection
    /// past [`STREAMS`] waits in its listener's backlog, never here.
    room: Arc<Semaphore>,
}

impl ToMachine {
    pub(super) fn new() -> ToMachine {
        ToMachine { connection: Mutex::new(None), room: Arc::new(Semaphore::new(STREAMS as usize)) }
    }

    /// Room for one more TCP connection, waited for.
    pub(super) async fn room(&self) -> OwnedSemaphorePermit {
        self.room.clone().acquire_owned().await.expect("never closed")
    }

    /// The forward connection, dialed with `dial` if there is none or it
    /// ended: one dial at a time, whose result every TCP connection
    /// waiting meanwhile takes.
    pub(super) async fn connection<F>(&self, dial: impl FnOnce() -> F) -> Result<Arc<Connection>, String>
    where
        F: Future<Output = Result<Connection, String>>,
    {
        let mut connection = self.connection.lock().await;
        if let Some(open) = connection.as_ref().filter(|c| c.ended().is_none()) {
            return Ok(open.clone());
        }
        let dialed = Arc::new(dial().await?);
        *connection = Some(dialed.clone());
        Ok(dialed)
    }
}

impl Drop for ToMachine {
    /// Its forwards are gone: the machine ends their TCP connections too.
    fn drop(&mut self) {
        if let Some(connection) = self.connection.get_mut().take() {
            connection.close();
        }
    }
}
