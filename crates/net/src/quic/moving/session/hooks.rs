//! What tests ask of a session (`test-hooks`): how many underlying
//! connections it holds and has open, how many resumes of it were begun
//! and how many ran out of time, how many times it was put back through
//! the relay, and a move held as it switches.

use super::Session;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

/// What tests count of a session, and where they hold it.
#[derive(Default)]
pub(super) struct Hooks {
    resumes: AtomicU64,
    out_of_time: AtomicU64,
    back_through_the_relay: AtomicU64,
    /// Where the next move's switch waits, if a test holds it.
    switch: Mutex<Option<Arc<SwitchHold>>>,
}

/// Tests: a move held as it switches, once the session is carried by the
/// connection it moved to and before it says so on it, until let go.
#[derive(Default)]
pub struct SwitchHold {
    reached: AtomicBool,
    go: Notify,
}

impl SwitchHold {
    /// Whether the move has come to it.
    pub fn reached(&self) -> bool {
        self.reached.load(Ordering::Acquire)
    }

    /// Let the move go on.
    pub fn let_go(&self) {
        self.go.notify_one();
    }
}

impl Session {
    /// A resume of it is begun.
    pub(crate) fn resume_begun(&self) {
        self.hooks.resumes.fetch_add(1, Ordering::Relaxed);
    }

    /// How many resumes of it were begun.
    pub(crate) fn resumes_begun(&self) -> u64 {
        self.hooks.resumes.load(Ordering::Relaxed)
    }

    /// A resume of it ran out of time, whatever its move was doing.
    pub(crate) fn resume_out_of_time(&self) {
        self.hooks.out_of_time.fetch_add(1, Ordering::Relaxed);
    }

    /// How many resumes of it ran out of time.
    pub(crate) fn resumes_out_of_time(&self) -> u64 {
        self.hooks.out_of_time.load(Ordering::Relaxed)
    }

    /// A move or a resume put it back through the relay, at the end that
    /// dialed it.
    pub(crate) fn back_through_the_relay(&self) {
        self.hooks.back_through_the_relay.fetch_add(1, Ordering::Relaxed);
    }

    /// How many times a move or a resume put it back through the relay.
    pub(crate) fn times_back_through_the_relay(&self) -> u64 {
        self.hooks.back_through_the_relay.load(Ordering::Relaxed)
    }

    /// Hold its next move as it switches ([`SwitchHold`]).
    pub(crate) fn hold_next_switch(&self) -> Arc<SwitchHold> {
        let hold = Arc::new(SwitchHold::default());
        *self.hooks.switch.lock().unwrap() = Some(hold.clone());
        hold
    }

    /// A move switches: it waits here while a test holds it.
    pub(crate) async fn switching_held(&self) {
        let Some(hold) = self.hooks.switch.lock().unwrap().take() else { return };
        hold.reached.store(true, Ordering::Release);
        hold.go.notified().await;
    }

    /// How many underlying connections it holds, open or not.
    pub(crate) fn held(&self) -> usize {
        1 + self.leaving.lock().unwrap().len()
    }

    /// How many of its underlying connections are open.
    pub(crate) fn open(&self) -> usize {
        let current = usize::from(self.current.lock().unwrap().conn.close_reason().is_none());
        let leaving = self.leaving.lock().unwrap();
        current + leaving.iter().filter(|left| left.conn.close_reason().is_none()).count()
    }
}
