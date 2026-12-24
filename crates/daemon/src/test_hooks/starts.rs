//! What tests do to terminals' starts and see of them: how many calls
//! from a terminal being started waited for its start to settle, how many
//! were refused at the bound, and which ended terminals' tokens the
//! daemon keeps; a start's request lost with its holder's connection, and
//! the sweep of a start whose holder went held and counted. Not in any
//! protocol.

use super::Stops;
use crate::Daemon;
use crate::link::{self, Link};
use anyhow::Result;
use std::sync::Arc;
use yori_proto::holder::ToHolder;
#[cfg(feature = "test-hooks")]
use {
    super::holds::HoldEnded,
    super::{held, set},
    std::sync::Mutex,
    std::sync::atomic::{AtomicBool, Ordering},
    tokio::sync::watch,
};

/// What tests asked of starts, and what they see of them.
#[cfg(feature = "test-hooks")]
#[derive(Default)]
pub(super) struct StartWaits {
    /// How many calls from a terminal being started waited.
    waited: watch::Sender<u64>,
    /// How many were refused at the bound.
    refused: watch::Sender<u64>,
    /// The next start's request is lost as its holder's connection breaks.
    lose_next_spawn: AtomicBool,
    /// The next sweep of records stops before it takes them.
    before_sweeping: Mutex<Option<Arc<HoldEnded>>>,
    before_checked_spawn: Mutex<Option<Arc<HoldEnded>>>,
    /// How many sweeps of records have finished.
    swept: watch::Sender<u64>,
}

impl Stops {
    pub(crate) fn before_checked_spawn(&self) {
        #[cfg(feature = "test-hooks")]
        held(&self.starts.before_checked_spawn, HoldEnded::hold);
    }

    /// A call from a terminal waits for its start to settle.
    pub(crate) fn caller_waits_for_start(&self) {
        #[cfg(feature = "test-hooks")]
        self.starts.waited.send_modify(|n| *n += 1);
    }

    /// A call from a terminal is refused: its start didn't settle in time.
    pub(crate) fn caller_refused_mid_start(&self) {
        #[cfg(feature = "test-hooks")]
        self.starts.refused.send_modify(|n| *n += 1);
    }

    /// The next sweep of records, its processes ended, before it takes the
    /// records (blocking the thread it runs on).
    pub(crate) fn before_sweeping_records(&self) {
        #[cfg(feature = "test-hooks")]
        held(&self.starts.before_sweeping, HoldEnded::wait);
    }

    /// A sweep of records has finished.
    pub(crate) fn records_swept(&self) {
        #[cfg(feature = "test-hooks")]
        self.starts.swept.send_modify(|n| *n += 1);
    }
}

impl Daemon {
    /// Ask `link`'s holder to start `spawn` as `id` ([`Link::spawn_as`]),
    /// unless a test asked that the request be lost as the connection
    /// breaks, before the holder reads it
    /// ([`Daemon::lose_next_start_with_its_holder`]).
    pub(crate) fn ask_spawn(
        &self,
        link: &Arc<Link>,
        id: u64,
        spawn: ToHolder,
        folder: Option<Arc<std::fs::File>>,
    ) -> Result<link::Answer> {
        #[cfg(feature = "test-hooks")]
        if self.stops.starts.lose_next_spawn.swap(false, Ordering::SeqCst) {
            let answer = link.spawn_lost(id)?;
            self.holder_gone(link, "a test broke it before the holder read a start");
            return Ok(answer);
        }
        link.spawn_pinned(id, spawn, folder)
    }
}

#[cfg(feature = "test-hooks")]
impl Daemon {
    /// How many calls from a terminal have waited for its start to settle.
    pub fn callers_waited_for_start(&self) -> watch::Receiver<u64> {
        self.stops.starts.waited.subscribe()
    }

    #[cfg(test)]
    pub(crate) fn pause_before_checked_spawn(&self) -> Arc<HoldEnded> {
        set(&self.stops.starts.before_checked_spawn)
    }

    /// How many calls from a terminal were refused at their greeting, their
    /// start not settled within its bound.
    pub fn callers_refused_mid_start(&self) -> watch::Receiver<u64> {
        self.stops.starts.refused.subscribe()
    }

    /// How many ended terminals' tokens the daemon keeps now.
    pub fn ended_tokens_kept(&self) -> usize {
        self.ended_tokens.lock().unwrap().len()
    }

    /// Whether the daemon keeps `token` as an ended terminal's now.
    pub fn keeps_ended_token(&self, token: &str) -> bool {
        self.ended_tokens.lock().unwrap().iter().any(|e| e.token == token)
    }

    /// The next start's request to its holder is lost, and the connection
    /// to that holder breaks, before the holder reads it: the daemon then
    /// reaches the holder again. For tests of what a broken connection
    /// leaves; not in any protocol.
    pub fn lose_next_start_with_its_holder(&self) {
        self.stops.starts.lose_next_spawn.store(true, Ordering::SeqCst);
    }

    /// The next sweep of records (a holder gone, or a start whose holder
    /// went) stops once it has ended their processes, before it takes the
    /// records, until the returned handle is let go. Not in any protocol.
    pub fn pause_before_sweeping_records(&self) -> Arc<HoldEnded> {
        set(&self.stops.starts.before_sweeping)
    }

    /// How many sweeps of records have finished.
    pub fn records_swept(&self) -> watch::Receiver<u64> {
        self.stops.starts.swept.subscribe()
    }
}
