//! The sizes on disk the daemon knows of its machine's linked worktrees:
//! measured in the background ([`measuring`]), kept in memory and in the state
//! folder beside the repositories found. An ask is answered at once with what
//! is known, starts the measuring of what isn't (or is as old as a search may
//! be, `worktree_search_age`), and never waits for it: who asked is told
//! again once each size its answer lacked is measured, or can't be.
//!
//! A size is one worktree's, never a path's: it is kept with when git
//! made that worktree, so one made later at the same path has none. It
//! is forgotten when the worktree is removed, or when git lists its
//! repository without it; never because a repository was left out of
//! one answer (it couldn't be read for a moment).

mod measuring;
#[cfg(test)]
mod tests;

use super::repositories::now;
use crate::TaskGuard;
use crate::log::{Log, log};
use crate::state::write_atomic;
use anyhow::{Context as _, Result};
pub(crate) use measuring::Walk;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use yori_proto::timers;

/// A linked worktree whose size is wanted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Wanted {
    /// Its folder.
    pub folder: String,
    /// When git made it, where known: with its folder, which worktree it
    /// is.
    pub made_at: Option<u64>,
    /// The repository it is a worktree of, by path.
    pub repository: String,
}

/// What one ask lists.
#[derive(Debug, Clone, Default)]
pub(crate) struct Asked {
    /// Every repository git listed the worktrees of, by path: those with
    /// no linked worktree too.
    pub repositories: Vec<String>,
    /// Their linked worktrees.
    pub worktrees: Vec<Wanted>,
}

/// One worktree's size, as it is kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    /// When git made the worktree measured.
    made_at: Option<u64>,
    /// Its repository.
    repository: String,
    /// The disk its folder uses, in bytes; `None` when it couldn't be
    /// measured (its walk didn't end in time).
    bytes: Option<u64>,
    /// When that was measured or given up, in milliseconds since 1970.
    at: u64,
}

impl Kept {
    /// It is to be measured again: as old as a search may be, or kept by
    /// a clock that was ahead of this one.
    fn is_old(&self) -> bool {
        let age = now().checked_sub(self.at).map(Duration::from_millis);
        age.is_none_or(|age| age > timers::get().worktree_search_age)
    }

    fn is_of(&self, wanted: &Wanted) -> bool {
        self.made_at == wanted.made_at
    }
}

/// Where the sizes are kept: a cache, written whole each time and
/// measured again when it can't be read.
fn file(home: &Path) -> PathBuf {
    home.join("state").join("worktree-sizes.json")
}

fn load(home: &Path) -> Option<BTreeMap<String, Kept>> {
    serde_json::from_slice(&std::fs::read(file(home)).ok()?).ok()
}

/// The sizes known, and the measuring of the rest.
pub(crate) struct Sizes {
    /// The daemon's home, whose state folder keeps the sizes; a daemon
    /// without one keeps them in memory only.
    home: Option<PathBuf>,
    log: Log,
    walk: Walk,
    known: Mutex<Known>,
    /// Held while the kept file is written, and taken before `known`, as
    /// the repositories' is.
    writing: Mutex<()>,
    /// Counts each time a worktree stops waiting to be measured.
    ended: watch::Sender<u64>,
    /// Those waiting to tell someone what was measured
    /// ([`Sizes::tell_once_measured`]): each ends by itself.
    telling: Mutex<Vec<TaskGuard>>,
}

#[derive(Default)]
struct Known {
    /// Each worktree's size, by its folder.
    kept: BTreeMap<String, Kept>,
    /// The worktrees still to measure, the one being measured first.
    waiting: VecDeque<Wanted>,
    /// The measuring thread runs.
    measuring: bool,
    /// The folders a walk is under way in: one given up on is here until
    /// it ends, if it ever does, and isn't walked again meanwhile.
    walking: BTreeSet<String>,
}

impl Sizes {
    /// Those the daemon before this one measured, if it kept any.
    pub(crate) fn new(home: Option<PathBuf>, log: Log) -> Arc<Sizes> {
        Sizes::measuring_as(home, log, Walk::real())
    }

    /// [`Sizes::new`], measuring as `walk` says.
    fn measuring_as(home: Option<PathBuf>, log: Log, walk: Walk) -> Arc<Sizes> {
        let kept = home.as_deref().and_then(load).unwrap_or_default();
        let known = Mutex::new(Known { kept, ..Known::default() });
        let (writing, ended, telling) = (Mutex::new(()), watch::Sender::new(0), Mutex::new(Vec::new()));
        Arc::new(Sizes { home, log, walk, known, writing, ended, telling })
    }

    /// The size known of each worktree `asked` lists, by folder, at once:
    /// those with none, or an old one, are measured behind this, and what
    /// is kept of a worktree a listed repository no longer has is
    /// forgotten.
    pub(crate) async fn of(self: &Arc<Self>, asked: Asked) -> Result<BTreeMap<String, u64>> {
        let sizes = self.clone();
        tokio::task::spawn_blocking(move || sizes.take(&asked)).await.context("taking the worktrees' sizes")
    }

    /// [`Sizes::of`]. Blocking: what it forgets is forgotten in the kept
    /// file too.
    fn take(self: &Arc<Self>, asked: &Asked) -> BTreeMap<String, u64> {
        let (sizes, forgot) = {
            let mut known = self.known.lock().unwrap();
            let forgot = known.forget_unlisted(asked);
            for wanted in &asked.worktrees {
                let fresh = known.kept.get(&wanted.folder).is_some_and(|kept| kept.is_of(wanted) && !kept.is_old());
                if !fresh && !known.waiting.contains(wanted) {
                    known.waiting.push_back(wanted.clone());
                }
            }
            self.measure_if_waiting(&mut known);
            let size = |wanted: &Wanted| {
                let kept = known.kept.get(&wanted.folder).filter(|kept| kept.is_of(wanted))?;
                Some((wanted.folder.clone(), kept.bytes?))
            };
            (asked.worktrees.iter().filter_map(size).collect(), forgot)
        };
        if forgot {
            self.forgotten();
        }
        sizes
    }

    /// The worktree at `folder` was removed: nothing is kept of its size,
    /// and none is measured for it.
    pub(crate) async fn forget(self: &Arc<Self>, folder: &str) -> Result<()> {
        let (sizes, folder) = (self.clone(), folder.to_string());
        let forgetting = tokio::task::spawn_blocking(move || {
            {
                let mut known = sizes.known.lock().unwrap();
                known.kept.remove(&folder);
                known.waiting.retain(|wanted| wanted.folder != folder);
            }
            sizes.forgotten();
        });
        forgetting.await.context("forgetting a removed worktree's size")
    }

    /// Something was forgotten: the kept file says so, and whoever waited
    /// for its size waits no more.
    fn forgotten(&self) {
        self.keep();
        self.ended.send_modify(|ended| *ended += 1);
    }

    /// Once none of `lacking` (worktrees [`Sizes::of`] gave no size for)
    /// waits to be measured any more, `tell` their sizes, once. One that
    /// couldn't be measured, or stopped being a worktree meanwhile, has
    /// none.
    pub(crate) fn tell_once_measured<Told>(
        self: &Arc<Self>,
        lacking: Vec<Wanted>,
        tell: impl FnOnce(BTreeMap<String, u64>) -> Told + Send + 'static,
    ) where
        Told: Future<Output = ()> + Send + 'static,
    {
        let sizes = self.clone();
        let mut ended = self.ended.subscribe();
        let told = TaskGuard::spawn(async move {
            loop {
                if let Some(measured) = sizes.measured(&lacking) {
                    return tell(measured).await;
                }
                // Nothing more will be measured: nothing is left to tell.
                if ended.changed().await.is_err() {
                    return;
                }
            }
        });
        let mut telling = self.telling.lock().unwrap();
        telling.retain(|told| !told.is_finished());
        telling.push(told);
    }

    /// The sizes of `worktrees`, once none of them waits to be measured.
    fn measured(&self, worktrees: &[Wanted]) -> Option<BTreeMap<String, u64>> {
        let known = self.known.lock().unwrap();
        if worktrees.iter().any(|wanted| known.waiting.contains(wanted)) {
            return None;
        }
        let size = |wanted: &Wanted| {
            let kept = known.kept.get(&wanted.folder).filter(|kept| kept.is_of(wanted))?;
            Some((wanted.folder.clone(), kept.bytes?))
        };
        Some(worktrees.iter().filter_map(size).collect())
    }

    /// What is known now, written to the state folder; a failure costs
    /// only the next daemon's first answers, so it is logged and no more.
    /// Blocking.
    fn keep(&self) {
        let Some(home) = &self.home else { return };
        let _writing = self.writing.lock().unwrap();
        let kept = self.known.lock().unwrap().kept.clone();
        let written = serde_json::to_vec(&kept).context("encoding the worktrees' sizes");
        if let Err(e) = written.and_then(|bytes| write_atomic(&file(home), &bytes)) {
            log!(self.log, "worktrees: their sizes aren't kept for the next daemon: {e:#}");
        }
    }
}

impl Known {
    /// Forget what is kept, and what waits, of every worktree a
    /// repository `asked` lists no longer has (or has another of at its
    /// path). A repository `asked` doesn't list keeps everything: it may
    /// only have been unreadable this once. Whether anything went.
    fn forget_unlisted(&mut self, asked: &Asked) -> bool {
        let listed = |repository: &String| asked.repositories.contains(repository);
        let (kept, waiting) = (self.kept.len(), self.waiting.len());
        self.kept.retain(|folder, kept| {
            let still = asked.worktrees.iter().any(|wanted| wanted.folder == *folder && kept.is_of(wanted));
            still || !listed(&kept.repository)
        });
        self.waiting.retain(|wanted| asked.worktrees.contains(wanted) || !listed(&wanted.repository));
        (kept, waiting) != (self.kept.len(), self.waiting.len())
    }
}
