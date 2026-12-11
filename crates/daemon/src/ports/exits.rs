//! Waiting, without a timer, for one of the processes holding a
//! terminal's ports to end: the system's queue of their ends (`os`), read
//! as the runtime says it is readable.

use std::collections::BTreeSet;
use std::os::fd::OwnedFd;
use tokio::io::unix::AsyncFd;

/// What the system gives to wait on the ends of some processes.
pub(super) enum ExitQueue {
    /// A descriptor readable once one has ended, and what must stay open
    /// for as long as it watches (Linux's pidfds).
    Watching { queue: OwnedFd, held: Vec<OwnedFd> },
    /// One had ended already.
    OneEnded,
}

/// The processes watched: [`Exits::ended`] returns once one has ended.
pub(super) struct Exits {
    /// `None`: one has ended already.
    queue: Option<AsyncFd<OwnedFd>>,
    _held: Vec<OwnedFd>,
}

impl Exits {
    /// Watch `pids`.
    pub(super) fn of(pids: &BTreeSet<u32>) -> std::io::Result<Exits> {
        match super::os::exit_queue(pids)? {
            ExitQueue::Watching { queue, held } => {
                // SAFETY: the `AsyncFd` owns the descriptor it watches (an
                // `OwnedFd`), so it stays open, and the same queue, for as
                // long as the `AsyncFd` lives.
                let queue = unsafe { AsyncFd::register(queue) }?;
                Ok(Exits { queue: Some(queue), _held: held })
            }
            ExitQueue::OneEnded => Ok(Exits { queue: None, _held: Vec::new() }),
        }
    }

    /// Returns once one of them has ended (at once if one had already).
    pub(super) async fn ended(&self) {
        let Some(queue) = &self.queue else { return };
        // An error from the runtime is no end: waiting goes on, as for
        // anything else, until output or the next lookup.
        if queue.readable().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

#[cfg(test)]
mod tests;
