//! The reads that may block on a file system a program names (a hung
//! network mount), run on a thread of their own and waited for at most a
//! bounded time.

use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::time::Duration;

/// The longest a read that may touch a file system a program names (its
/// command line, the stat of its script) is waited for.
pub(super) const SLOW_READ: Duration = Duration::from_millis(200);

/// Runs the reads that may block on a file system (a hung network mount:
/// a script's stat, a command line whose process is stuck in one) on a
/// thread of their own, each waited for at most [`SLOW_READ`]. One that
/// takes longer leaves the thread busy, and until it is done such reads
/// are skipped (no script is told), so nothing stalls the prober.
pub struct Slow {
    tx: Option<mpsc::Sender<Box<dyn FnOnce() + Send>>>,
    busy: Arc<std::sync::atomic::AtomicBool>,
    /// How long each read is waited for: [`SLOW_READ`], longer in tests
    /// whose reads must come back however loaded the machine is.
    wait: Duration,
}

impl Slow {
    /// Its thread, or (if one can't start) none: then slow reads are never made.
    pub fn start() -> Slow {
        Slow::waiting(SLOW_READ)
    }

    /// [`Slow::start`], each read waited for at most `wait`.
    pub(super) fn waiting(wait: Duration) -> Slow {
        let (tx, rx) = mpsc::channel::<Box<dyn FnOnce() + Send>>();
        let started = std::thread::Builder::new().name("yori holder program reads".into()).spawn(move || {
            while let Ok(job) = rx.recv() {
                job();
            }
        });
        Slow { tx: started.ok().map(|_| tx), busy: Arc::default(), wait }
    }

    /// `read`'s answer, if it comes within its wait ([`SLOW_READ`]) and no
    /// earlier one is still running.
    pub(super) fn run<R: Send + 'static>(&self, read: impl FnOnce() -> R + Send + 'static) -> Option<R> {
        self.run_within(read, self.wait)
    }

    /// [`Slow::run`], waiting at most `wait`.
    pub(super) fn run_within<R: Send + 'static>(
        &self,
        read: impl FnOnce() -> R + Send + 'static,
        wait: Duration,
    ) -> Option<R> {
        let tx = self.tx.as_ref()?;
        if self.busy.swap(true, Ordering::AcqRel) {
            return None;
        }
        let (answer, answered) = mpsc::sync_channel(1);
        let busy = self.busy.clone();
        let job = Box::new(move || {
            let r = read();
            busy.store(false, Ordering::Release);
            let _ = answer.send(r);
        });
        if tx.send(job).is_err() {
            return None;
        }
        answered.recv_timeout(wait).ok()
    }
}
