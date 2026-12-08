//! What a test holds the daemon with: a stop it waits at until told go
//! ([`Pause`]), and one that holds a thread until let go ([`HoldEnded`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// Where something blocking stops, a thread held until a test lets it
/// go ([`Daemon::pause_before_removing_ended`] and the rest).
#[derive(Debug, Default)]
pub struct HoldEnded {
    /// Notified once a terminal has stopped there.
    pub reached: tokio::sync::Notify,
    gone: Mutex<bool>,
    let_go: std::sync::Condvar,
}

impl HoldEnded {
    /// Let the terminal go on.
    pub fn let_go(&self) {
        *self.gone.lock().unwrap() = true;
        self.let_go.notify_all();
    }

    pub(super) fn hold(&self) {
        // Off the runtime's worker: tasks it had queued (an event sender
        // just woken, say) run elsewhere meanwhile.
        let multi = tokio::runtime::Handle::try_current()
            .is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
        if multi {
            tokio::task::block_in_place(|| self.wait());
        } else {
            self.wait();
        }
    }

    pub(super) fn wait(&self) {
        self.reached.notify_one();
        let mut gone = self.gone.lock().unwrap();
        while !*gone {
            gone = self.let_go.wait(gone).unwrap();
        }
    }
}

impl crate::Daemon {
    /// The next join that failed stops before its invite is free, until the
    /// returned handle's `go` is notified. For tests of a retry just then; not
    /// in any protocol.
    pub fn pause_before_letting_go(&self) -> std::sync::Arc<Pause> {
        super::set_pause(&self.stops.asked.before_letting_go)
    }
}

/// Where a test stops the daemon, waiting there until it says go
/// ([`Daemon::pause_in_leave`] and the rest).
pub struct Pause {
    /// Notified once something has stopped here.
    pub reached: tokio::sync::Notify,
    /// Notify it to let it go on.
    pub go: tokio::sync::Notify,
    /// Only the first to get here stops.
    armed: AtomicBool,
}

impl Pause {
    /// One the first to get there stops at.
    pub(super) fn armed() -> Pause {
        Pause { reached: Default::default(), go: Default::default(), armed: AtomicBool::new(true) }
    }

    pub(super) async fn hold(&self) {
        if self.armed.swap(false, Ordering::SeqCst) {
            self.reached.notify_one();
            self.go.notified().await;
        }
    }
}
