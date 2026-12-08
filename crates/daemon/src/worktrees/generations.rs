//! The order of a daemon's lists of worktrees and its removals: each takes a
//! generation, a number that only grows, so a client tells a list read after a
//! removal from one read before it by comparing the two.
//!
//! A daemon counts on from its clock at its start, in microseconds since
//! 1970, and never from at or below the **floor** the daemon before it
//! kept in the state folder: the last generation given when a removal
//! last took one. So a daemon started later gives generations after
//! every removal an earlier one made, even if the machine's clock was
//! set back between them.

use crate::log::{Log, log};
use crate::state::write_atomic;
use anyhow::{Context as _, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) struct Generations {
    next: AtomicU64,
    /// The daemon's home, whose state folder keeps the floor; a daemon
    /// without one keeps none.
    home: Option<PathBuf>,
    log: Log,
    /// Held while the floor is written: each write is of the last
    /// generation given then, so the file never ends lower than an
    /// earlier write left it.
    keeping: Mutex<()>,
}

/// Where the floor is kept: one number, written whole each time.
fn file(home: &Path) -> PathBuf {
    home.join("state").join("worktree-generation")
}

/// The floor kept in `home`; `None` when none is: no daemon there has
/// removed a worktree yet.
fn kept(home: &Path) -> Result<Option<u64>> {
    let floor = match std::fs::read_to_string(file(home)) {
        Ok(floor) => floor,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    floor.trim().parse().map(Some).with_context(|| format!("{floor:?} is no generation"))
}

impl Generations {
    /// Counting on from this machine's clock now, above the floor the
    /// daemon before this one kept in `home`.
    pub(crate) fn new(home: Option<PathBuf>, log: Log) -> Arc<Generations> {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_micros());
        Generations::starting(u64::try_from(since).unwrap_or(u64::MAX), home, log)
    }

    /// As [`Generations::new`], with the clock saying `clock`. With no
    /// floor kept, the clock alone is counted from; one that can't be
    /// read is the same, and the log says so: it never keeps a daemon
    /// from starting.
    fn starting(clock: u64, home: Option<PathBuf>, log: Log) -> Arc<Generations> {
        let above_the_floor = match home.as_deref().map(kept) {
            Some(Ok(Some(floor))) => floor.saturating_add(1),
            Some(Ok(None)) | None => 0,
            Some(Err(e)) => {
                log!(
                    log,
                    "worktrees: no generation kept by an earlier daemon was read, so they count on from the clock alone: {e:#}"
                );
                0
            }
        };
        let next = AtomicU64::new(clock.max(above_the_floor));
        Arc::new(Generations { next, home, log, keeping: Mutex::new(()) })
    }

    /// The next generation, for a list: after every one taken before it.
    pub(crate) fn take(&self) -> u64 {
        self.next.fetch_add(1, Ordering::SeqCst)
    }

    /// The next generation, for a removal, kept as the floor before it is
    /// given: the next daemon's lists are after it whatever its clock
    /// says.
    pub(crate) async fn take_for_a_removal(self: &Arc<Self>) -> Result<u64> {
        let taking = self.clone();
        let taken = tokio::task::spawn_blocking(move || {
            let generation = taking.take();
            taking.keep();
            generation
        });
        taken.await.context("keeping a removal's generation")
    }

    /// The last generation given, written to the state folder. A failure
    /// costs the order only across a restart with the clock set back, so
    /// it is logged and no more. Blocking.
    fn keep(&self) {
        let Some(home) = &self.home else { return };
        let _keeping = self.keeping.lock().unwrap();
        let last = self.next.load(Ordering::SeqCst).saturating_sub(1);
        if let Err(e) = write_atomic(&file(home), last.to_string().as_bytes()) {
            log!(self.log, "worktrees: the last generation isn't kept for the next daemon: {e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktrees::scratch::Scratch;

    /// A daemon's home in `scratch`, with its state folder.
    fn home(scratch: &Scratch) -> Option<PathBuf> {
        Some(scratch.folder("yori/state").parent().unwrap().to_path_buf())
    }

    /// A log, and what was written to it.
    fn logged() -> (Log, Arc<Mutex<Vec<String>>>) {
        let said = Arc::new(Mutex::new(Vec::new()));
        let into = said.clone();
        (Log::to(move |message| into.lock().unwrap().push(message.to_string())), said)
    }

    #[test]
    fn each_generation_is_after_the_last_and_a_later_daemons_after_an_earlier_ones() {
        let earlier = Generations::new(None, Log::stderr());
        let taken = [earlier.take(), earlier.take(), earlier.take()];
        assert!(taken[0] < taken[1] && taken[1] < taken[2]);
        // A daemon started a moment later, however few it gave before.
        std::thread::sleep(std::time::Duration::from_millis(2));
        assert!(Generations::new(None, Log::stderr()).take() > taken[2]);
        assert_eq!(Generations::starting(7, None, Log::stderr()).take(), 7);
    }

    #[tokio::test]
    async fn a_daemon_whose_clock_was_set_back_still_lists_after_an_earlier_daemons_removal() {
        let scratch = Scratch::new();
        let earlier = Generations::starting(1_000_000, home(&scratch), Log::stderr());
        let listed_before = earlier.take();
        let removed = earlier.take_for_a_removal().await.unwrap();
        assert!(listed_before < removed);
        // Lists don't write: only a removal's generation needs keeping.
        let listed_after = earlier.take();
        assert_eq!(kept(&home(&scratch).unwrap()).unwrap(), Some(removed));

        // The next daemon's clock says a time long before.
        let (log, said) = logged();
        let restarted = Generations::starting(5, home(&scratch), log);
        let listed = restarted.take();
        assert!(listed > removed, "list {listed} of the restarted daemon isn't after removal {removed}");
        assert_eq!(*said.lock().unwrap(), Vec::<String>::new());
        // A clock ahead of the floor is counted on from as ever.
        let ahead = Generations::starting(9_000_000, home(&scratch), Log::stderr());
        assert_eq!(ahead.take(), 9_000_000);
        assert!(listed_after < 9_000_000);
    }

    #[tokio::test]
    async fn a_floor_that_cant_be_read_leaves_the_clock_and_says_so_and_none_kept_says_nothing() {
        let scratch = Scratch::new();
        // A home no daemon has removed a worktree in: nothing is amiss.
        let (log, said) = logged();
        assert_eq!(Generations::starting(42, home(&scratch), log).take(), 42);
        assert!(said.lock().unwrap().is_empty());
        scratch.file("yori/state/worktree-generation", "not a number\n");
        let (log, said) = logged();
        assert_eq!(Generations::starting(42, home(&scratch), log).take(), 42);
        let told = said.lock().unwrap().clone();
        assert!(told.len() == 1 && told[0].contains("count on from the clock alone"), "{told:?}");
        // With no state folder to keep it in, the removal is still given
        // its generation, and the log says it wasn't kept.
        let (log, said) = logged();
        let homeless = Generations::starting(42, Some(scratch.path().join("nowhere")), log);
        assert_eq!(homeless.take_for_a_removal().await.unwrap(), 42);
        assert!(said.lock().unwrap().last().unwrap().contains("isn't kept for the next daemon"));
        // A daemon with no home keeps none and says nothing.
        let (log, said) = logged();
        assert_eq!(Generations::starting(42, None, log).take_for_a_removal().await.unwrap(), 42);
        assert!(said.lock().unwrap().is_empty());
    }
}
