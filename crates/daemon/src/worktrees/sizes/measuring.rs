//! The measuring of the worktrees that wait for a size: one at a time on
//! a thread of its own (`worktree-sizes`), each walk on a fresh thread
//! (`worktree-size`) and given up on after [`WALK_LIMIT`], so a folder
//! that never answers (a mount gone stale) holds up no other worktree's
//! size and nobody waiting to be told.

use super::{Kept, Known, Sizes, Wanted};
use crate::log::log;
use crate::worktrees::repositories::now;
use crate::worktrees::size::on_disk;
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::Duration;

/// How long one worktree's walk may take. A 24 GB worktree of 40,000
/// files takes 0.4 s on the dev machine, not cached; a hundred times that
/// many files on a slow disk still ends well within this.
const WALK_LIMIT: Duration = Duration::from_secs(60);

/// Starts `run` on a new thread called `name`.
type Start = fn(&str, Box<dyn FnOnce() + Send>) -> std::io::Result<()>;

/// How worktrees are measured.
#[derive(Clone)]
pub(crate) struct Walk {
    /// The disk a folder uses, in bytes. Blocking.
    pub measure: Arc<dyn Fn(&Path) -> u64 + Send + Sync>,
    /// How long that may take for one worktree.
    pub limit: Duration,
    /// How its threads are started.
    pub start: Start,
}

impl Walk {
    /// As every daemon measures.
    pub(crate) fn real() -> Walk {
        Walk { measure: Arc::new(on_disk), limit: WALK_LIMIT, start: on_a_thread }
    }
}

fn on_a_thread(name: &str, run: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    std::thread::Builder::new().name(name.into()).spawn(run).map(drop)
}

impl Sizes {
    /// Start measuring what waits, unless that is under way. When its
    /// thread can't be started nothing can be measured for now: what
    /// waits is kept as not measured, so nobody waits for it.
    pub(super) fn measure_if_waiting(self: &Arc<Self>, known: &mut Known) {
        if known.waiting.is_empty() || known.measuring {
            return;
        }
        let measuring = self.clone();
        match (self.walk.start)("worktree-sizes", Box::new(move || measuring.measure_waiting())) {
            Ok(()) => known.measuring = true,
            Err(e) => {
                log!(self.log, "worktrees: nothing is measured for now: starting a thread failed: {e}");
                for wanted in std::mem::take(&mut known.waiting) {
                    known.keep_size(wanted, None);
                }
                self.ended.send_modify(|ended| *ended += 1);
            }
        }
    }

    /// Measure every worktree waiting, one at a time, on this thread:
    /// each kept, and told to whoever waits, as it ends. Whoever is told
    /// the last one ended finds the measuring stopped.
    fn measure_waiting(self: Arc<Self>) {
        let mut next = self.known.lock().unwrap().next_to_measure();
        while let Some(measured) = next {
            let bytes = self.walk_within_the_limit(&measured.folder);
            next = {
                let mut known = self.known.lock().unwrap();
                // Forgotten, removed or made again during the walk: what
                // was measured isn't the size of anything listed.
                let still_wanted = known.waiting.contains(&measured);
                known.waiting.retain(|wanted| *wanted != measured);
                if still_wanted {
                    known.keep_size(measured, bytes);
                }
                known.next_to_measure()
            };
            self.keep();
            self.ended.send_modify(|ended| *ended += 1);
        }
    }

    /// The disk `folder` uses, walked on a thread of its own; `None` when
    /// the walk doesn't end within the limit (it is left to itself, and
    /// the folder isn't walked again while it goes on) or can't start.
    fn walk_within_the_limit(self: &Arc<Self>, folder: &str) -> Option<u64> {
        if !self.known.lock().unwrap().walking.insert(folder.to_string()) {
            return None;
        }
        let (done, walked) = mpsc::channel();
        let (sizes, walk, walking) = (self.clone(), self.walk.clone(), folder.to_string());
        let run = move || {
            let bytes = (walk.measure)(Path::new(&walking));
            sizes.known.lock().unwrap().walking.remove(&walking);
            // Nobody waits for one given up on.
            let _ = done.send(bytes);
        };
        if let Err(e) = (self.walk.start)("worktree-size", Box::new(run)) {
            self.known.lock().unwrap().walking.remove(folder);
            log!(self.log, "worktrees: {folder} isn't measured: starting a thread failed: {e}");
            return None;
        }
        let bytes = walked.recv_timeout(self.walk.limit).ok();
        if bytes.is_none() {
            log!(self.log, "worktrees: {folder} isn't measured: its walk took over {:?}", self.walk.limit);
        }
        bytes
    }
}

impl Known {
    /// The worktree to measure next, the one waiting first; with none
    /// left, the measuring stops, under the lock that found none, so a
    /// worktree asked of meanwhile starts it again.
    fn next_to_measure(&mut self) -> Option<Wanted> {
        let next = self.waiting.front().cloned();
        self.measuring = next.is_some();
        next
    }

    /// Keep `bytes` as the size of `wanted` as of now; `None`: it
    /// couldn't be measured, which holds as long as a size does.
    fn keep_size(&mut self, wanted: Wanted, bytes: Option<u64>) {
        let Wanted { folder, made_at, repository } = wanted;
        self.kept.insert(folder, Kept { made_at, repository, bytes, at: now() });
    }
}
