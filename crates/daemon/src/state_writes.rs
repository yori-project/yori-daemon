//! The state files' writes: each one begun and counted, and all of them
//! stopped, waiting for those in progress, once a daemon hands over.

use crate::Daemon;
use std::sync::Mutex;

impl Daemon {
    /// From now on, write nothing in the home: wait for any state file
    /// being written (in the background, off the async threads, as things
    /// change) to be finished, and start no other. Call it before removing
    /// the home of a daemon that runs in-process (a test's or the scenario
    /// harness's scratch home), so no write lands while it is removed and
    /// leaves the file behind. Blocks only for a write in progress.
    pub fn stop_writing(&self) {
        self.writes.stop();
        self.history.stop();
        self.chat_relays.seal();
    }
}

/// The state files' writes: each is begun ([`Writes::begin`]) and counted
/// until it is done; once stopped, none begins and [`Writes::stop`] has
/// waited for the last.
#[derive(Default)]
pub(crate) struct Writes {
    /// Stopped, and how many are in progress.
    state: Mutex<(bool, u32)>,
    done: std::sync::Condvar,
}

/// A write in progress: counted until dropped.
pub(crate) struct Writing<'a>(&'a Writes);

impl Writes {
    /// A write may begin, unless writing has stopped.
    pub(crate) fn begin(&self) -> Option<Writing<'_>> {
        let mut state = self.state.lock().unwrap();
        if state.0 {
            return None;
        }
        state.1 += 1;
        Some(Writing(self))
    }

    /// No write begins from now on; returns once none is in progress.
    pub(crate) fn stop(&self) {
        let mut state = self.state.lock().unwrap();
        state.0 = true;
        while state.1 > 0 {
            state = self.done.wait(state).unwrap();
        }
    }
}

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        state.1 -= 1;
        if state.1 == 0 {
            self.0.done.notify_all();
        }
    }
}
