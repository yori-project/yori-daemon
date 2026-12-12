//! The forward connection a machine is reached on: dialed when a TCP
//! connection first needs it, shared by every forward to that machine,
//! and dialed again by the next TCP connection once it has ended.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};
use yori_net::quic::Connection;
use yori_net::quic::forward::STREAMS;

/// One machine's forward connection, and room for the TCP connections it
/// carries.
pub(super) struct ToMachine {
    /// What the last dial gave: held while a dial is made, so one is made
    /// at a time.
    dialed: Mutex<Option<Dialed>>,
    /// How many dials have ended: more after a TCP connection waits for
    /// `dialed` than before, and it waited for a dial, whose result it
    /// takes ([`ToMachine::connection`]).
    dials: AtomicU64,
    /// One permit for each TCP connection it carries: a TCP connection
    /// past [`STREAMS`] waits in its listener's backlog, never here.
    room: Arc<Semaphore>,
}

/// What a dial gave: the forward connection, or why there is none.
type Dialed = Result<Arc<Connection>, String>;

impl ToMachine {
    pub(super) fn new() -> ToMachine {
        let room = Arc::new(Semaphore::new(STREAMS as usize));
        ToMachine { dialed: Mutex::new(None), dials: AtomicU64::new(0), room }
    }

    /// Room for one more TCP connection, waited for.
    pub(super) async fn room(&self) -> OwnedSemaphorePermit {
        self.room.clone().acquire_owned().await.expect("never closed")
    }

    /// The forward connection, dialed with `dial` if there is none or it
    /// ended: one dial at a time, whose result, a failure too, every TCP
    /// connection that waited for it takes. A browser opens six at once:
    /// with the machine down, each dialing in turn would take six times
    /// as long to fail. A TCP connection that comes after a failed dial
    /// ended dials again.
    pub(super) async fn connection<F>(&self, dial: impl FnOnce() -> F) -> Result<Arc<Connection>, String>
    where
        F: Future<Output = Result<Connection, String>>,
    {
        let dials_before = self.dials.load(Ordering::Acquire);
        let mut dialed = self.dialed.lock().await;
        match dialed.as_ref() {
            Some(Ok(open)) if open.ended().is_none() => return Ok(open.clone()),
            Some(Err(why)) if self.dials.load(Ordering::Acquire) != dials_before => return Err(why.clone()),
            _ => {}
        }
        let result = dial().await.map(Arc::new);
        *dialed = Some(result.clone());
        self.dials.fetch_add(1, Ordering::Release);
        result
    }
}

impl Drop for ToMachine {
    /// Its forwards are gone: the machine ends their TCP connections too.
    fn drop(&mut self) {
        if let Some(Ok(connection)) = self.dialed.get_mut().take() {
            connection.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    /// A browser opens six TCP connections at once to a machine that is
    /// down: one dial, its failure every one's; the next TCP connection
    /// after it dials again.
    #[tokio::test]
    async fn a_failed_dial_is_every_waiting_tcp_connection_s_and_the_next_dials_again() {
        let to = ToMachine::new();
        let dials = AtomicU32::new(0);
        let dial = || async {
            dials.fetch_add(1, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_millis(50)).await;
            Err::<Connection, _>("the machine is down".to_string())
        };
        let browser = (0..6).map(|_| to.connection(dial));
        let answers = futures_util::future::join_all(browser).await;
        assert!(answers.iter().all(|a| a.as_ref().err().map(String::as_str) == Some("the machine is down")));
        assert_eq!(dials.load(Ordering::Relaxed), 1, "one dial for those waiting");
        assert!(to.connection(dial).await.is_err());
        assert_eq!(dials.load(Ordering::Relaxed), 2, "the next dials again");
    }
}
