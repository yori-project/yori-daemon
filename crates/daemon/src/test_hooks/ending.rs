//! Where an end of a terminal's program stops: decided and noted, before
//! it is sent to its holder; and where an attach that may race one stops:
//! watching its terminal, not yet in its session.

#[cfg(feature = "test-hooks")]
use super::holds::HoldEnded;
#[cfg(feature = "test-hooks")]
use crate::Daemon;
#[cfg(feature = "test-hooks")]
use std::sync::{Arc, Mutex};

/// Where the next end stops, as a test asked.
#[derive(Default)]
pub(crate) struct EndingStops {
    #[cfg(feature = "test-hooks")]
    before_sending: Mutex<Option<Arc<HoldEnded>>>,
    #[cfg(feature = "test-hooks")]
    before_joining: Mutex<Option<Arc<HoldEnded>>>,
}

impl EndingStops {
    /// The next end, checked and noted in its record, before it is sent
    /// to its holder: under the records' lock and the terminal's
    /// (blocking the thread it runs on).
    pub(crate) fn before_sending(&self) {
        #[cfg(feature = "test-hooks")]
        super::held(&self.before_sending, HoldEnded::hold);
    }

    /// The next attach, watching its terminal but not yet in its session:
    /// under the sessions' lock (blocking the thread it runs on).
    pub(crate) fn before_joining(&self) {
        #[cfg(feature = "test-hooks")]
        super::held(&self.before_joining, HoldEnded::hold);
    }
}

#[cfg(feature = "test-hooks")]
impl Daemon {
    /// The next end of a terminal's program stops once it is checked and
    /// noted, before it is sent to its holder, holding the records' lock
    /// and the terminal's (so its thread is blocked: use a multi-threaded
    /// runtime), until the returned handle is let go. For tests of what
    /// races an end; not in any protocol.
    pub fn pause_before_ending_sent(&self) -> Arc<HoldEnded> {
        super::set(&self.stops.ending.before_sending)
    }

    /// The next attach stops once it watches its terminal, before it joins
    /// the terminal's session, holding the sessions' lock (so its thread
    /// is blocked: use a multi-threaded runtime), until the returned handle
    /// is let go. For tests of a checked end racing an attach; not in any
    /// protocol.
    pub fn pause_before_joining(&self) -> Arc<HoldEnded> {
        super::set(&self.stops.ending.before_joining)
    }
}
