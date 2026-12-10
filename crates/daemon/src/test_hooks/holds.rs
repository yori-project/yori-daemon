//! What a test holds the daemon with: a stop it waits at until told go
//! ([`Pause`]), and one that holds a thread until let go ([`HoldEnded`]).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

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
    /// Let the terminal go on. Tests call it from destructors, so it, and
    /// the wait it ends, take the lock even if a panicking thread left it
    /// poisoned.
    pub fn let_go(&self) {
        *self.gone.lock().unwrap_or_else(PoisonError::into_inner) = true;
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
        let mut gone = self.gone.lock().unwrap_or_else(PoisonError::into_inner);
        while !*gone {
            gone = self.let_go.wait(gone).unwrap_or_else(PoisonError::into_inner);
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

#[cfg(test)]
mod tests {
    use super::HoldEnded;
    use std::sync::Arc;

    /// A test that panics holding a hold's lock (a test thread failing
    /// there) leaves it poisoned: letting go, from a destructor as tests
    /// do, still ends the wait, never panicking a second time.
    #[test]
    fn letting_go_of_a_poisoned_hold_ends_its_wait() {
        let hold = Arc::new(HoldEnded::default());
        let poisoning = hold.clone();
        let poisoned = std::thread::spawn(move || {
            let _gone = poisoning.gone.lock().unwrap();
            panic!("a test failing while it holds the lock");
        });
        assert!(poisoned.join().is_err());
        let waiting = hold.clone();
        let waited = std::thread::spawn(move || waiting.wait());
        hold.let_go();
        waited.join().expect("the wait panicked");
    }
}
