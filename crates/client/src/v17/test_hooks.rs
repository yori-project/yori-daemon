//! What tests reach into a client by: counters of what it did, and ways
//! to have a machine, a connection or the network act as a test needs.

use super::{Core, LOCAL, Rd, Way, Wr};
use crate::{Error, Options};
use std::sync::Arc;
#[cfg(feature = "test-hooks")]
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// What tests have a client do that no person can choose.
#[cfg(feature = "test-hooks")]
#[derive(Default)]
pub(super) struct ForTests {
    /// Every closing packet's reason is taken as lost, as one the network
    /// dropped ([`Core::lose_close_reasons`]).
    pub(super) loses_close_reasons: AtomicBool,
    /// Each connection offers major 1 and is greeted in it
    /// ([`crate::Client::connect_in_major_one_for_tests`]).
    pub(super) speaks_major_one: AtomicBool,
}

#[cfg(feature = "test-hooks")]
impl crate::Client {
    /// Tests only: [`crate::Client::connect_with`], each connection
    /// offering major 1 and greeted in it, which clients don't offer
    /// until it carries every message they send. A seam for tests, never
    /// a setting.
    pub async fn connect_in_major_one_for_tests(options: Options) -> Result<crate::Client, Error> {
        let core = Core::new(options, Way::Local);
        core.for_tests.speaks_major_one.store(true, Ordering::Relaxed);
        let runtime = Arc::new(crate::Runtime::new()?);
        let (core, task) = runtime.run(Core::connect_as(core)).await??;
        runtime.tasks.lock().unwrap().push(task);
        Ok(crate::Client { core, runtime })
    }
}

impl Core {
    /// Tests only: how many doubts ended with the connection kept, with
    /// a fresh one in its place, with it ended, and with it left to its
    /// timers.
    #[cfg(feature = "test-hooks")]
    pub fn doubts(&self) -> (u64, u64, u64, u64) {
        let d = &self.doubts;
        let n = |count: &AtomicU64| count.load(Ordering::Relaxed);
        (n(&d.kept), n(&d.replaced), n(&d.ended), n(&d.left))
    }

    /// Tests only: how many times the transport was asked to dial.
    #[cfg(feature = "test-hooks")]
    pub fn dials(&self) -> u64 {
        self.dials.load(Ordering::Relaxed)
    }

    /// Tests only: how many times it got in at the machine it dials, and
    /// how many times it said that machine was offline.
    #[cfg(feature = "test-hooks")]
    pub fn reaches(&self) -> (u64, u64) {
        (self.got_in.load(Ordering::Relaxed), self.said_offline.load(Ordering::Relaxed))
    }

    /// Tests only: from now on, take every closing packet's reason as
    /// lost, as if the network dropped it: what a machine says on a
    /// connection's stream is all this client hears of why it ended.
    #[cfg(feature = "test-hooks")]
    pub fn lose_close_reasons(&self) {
        self.for_tests.loses_close_reasons.store(true, Ordering::Relaxed);
    }

    /// Tests only: as if the machine had just said nothing listens there.
    #[cfg(feature = "test-hooks")]
    pub fn told_not_listening_for_tests(&self) {
        if let Some(quic) = self.link.borrow().as_ref().and_then(|l| l._quic.as_ref()) {
            quic.path().told_not_listening();
        }
    }

    /// Tests only: a core of the home `home` that connects to nothing by
    /// itself (the test plays the daemon: [`crate::fake`]).
    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) fn for_tests(home: std::path::PathBuf) -> Arc<Core> {
        let options = Options { name: Some("fake".into()), start_again: false, ..Options::new(home) };
        Arc::new(Core::new(options, Way::Local))
    }

    /// Tests only: end the connection now, as a daemon going away does.
    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) fn end_for_tests(&self) {
        if let Some(link) = self.link.borrow().clone() {
            link.end();
        }
    }

    /// Tests only: say hello on `r` and `w` as on this machine's socket,
    /// and subscribe ([`Core::establish`]).
    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) async fn establish_for_tests(self: &Arc<Self>, r: Rd, w: Wr) -> Result<(), Error> {
        self.establish(r, w, LOCAL, None).await
    }

    /// Tests only: drop the connection and stay away until `hold` is false.
    #[cfg(feature = "test-hooks")]
    pub fn hold(&self, hold: bool) {
        self.held.send_replace(hold);
        if hold && let Some(link) = self.link.borrow().clone() {
            link.end();
        }
    }
}
