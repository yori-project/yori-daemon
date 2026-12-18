//! The repositories the daemon knows of: what its last
//! search of the home found, kept in memory and in its state folder, so
//! an ask is answered at once, after a restart too. A search runs on a
//! thread of its own, only when an ask finds the last one too old (or
//! none yet): never on a timer.

use super::search::{Bounds, Scope, search};
use crate::log::{Log, log};
use crate::state::write_atomic;
use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;
use yori_proto::timers;

/// What one search found, as it is kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Searched {
    /// When the search ended, in milliseconds since 1970.
    pub at: u64,
    /// It stopped at one of its bounds.
    pub cut: bool,
    /// The folders holding `.git`, by path.
    pub repositories: Vec<String>,
}

/// Where the last search is kept: a cache, written whole each time and
/// searched for again when it can't be read.
fn file(home: &Path) -> PathBuf {
    home.join("state").join("worktrees.json")
}

#[derive(Serialize, Deserialize)]
struct Cached {
    scope: Scope,
    #[serde(flatten)]
    result: Searched,
}

fn load(home: &Path, scope: &Scope) -> Option<Searched> {
    let cached: Cached = serde_json::from_slice(&std::fs::read(file(home)).ok()?).ok()?;
    (cached.scope == *scope).then_some(cached.result)
}

fn save(home: &Path, searched: &Cached) -> Result<()> {
    write_atomic(&file(home), &serde_json::to_vec(searched).context("encoding the repositories found")?)
}

/// This machine's clock, in milliseconds since 1970.
pub(super) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
}

/// The repositories known, and the search that finds them.
pub(crate) struct Repositories {
    pub(crate) scope: Scope,
    /// The daemon's home, whose state folder keeps the last search; a
    /// daemon without one keeps it in memory only.
    home: Option<PathBuf>,
    bounds: Bounds,
    log: Log,
    known: Mutex<Known>,
    /// Held while the kept file is written, and taken before `known`:
    /// each write is of what is known then, so the file never ends as an
    /// older state than memory's, and two writes never share a temp file.
    writing: Mutex<()>,
    /// Counts the searches that have ended.
    ended: watch::Sender<u64>,
}

struct Known {
    last: Option<Searched>,
    searching: bool,
}

impl Repositories {
    /// Those the daemon before this one found, if it kept any.
    pub(crate) fn new(scope: Scope, home: Option<PathBuf>, bounds: Bounds, log: Log) -> Arc<Repositories> {
        let last = home.as_deref().and_then(|path| load(path, &scope));
        let known = Mutex::new(Known { last, searching: false });
        let (writing, ended) = (Mutex::new(()), watch::Sender::new(0));
        Arc::new(Repositories { scope, home, bounds, log, known, writing, ended })
    }

    /// What the last search found, at once; a new search starts behind it
    /// when that one is older than `worktree_search_age`, and what it finds
    /// shows the next time. Only with no search to answer from does this
    /// wait for one.
    pub(crate) async fn found(self: &Arc<Self>) -> Result<Searched> {
        let mut ended = self.ended.subscribe();
        loop {
            if let Some(last) = self.last_and_search_if_old()? {
                return Ok(last);
            }
            ended.changed().await.context("the search of the home ended without an answer")?;
        }
    }

    fn last_and_search_if_old(self: &Arc<Self>) -> Result<Option<Searched>> {
        let mut known = self.known.lock().unwrap();
        // No age: never searched, or kept by a clock that was ahead of
        // this one, which would otherwise never be searched again.
        let age = known.last.as_ref().and_then(|last| now().checked_sub(last.at)).map(Duration::from_millis);
        let old = age.is_none_or(|age| age > timers::get().worktree_search_age);
        if old && !known.searching {
            let searching = self.clone();
            let thread = std::thread::Builder::new().name("worktree-search".into());
            thread.spawn(move || searching.search()).context("starting the search of the home")?;
            known.searching = true;
        }
        Ok(known.last.clone())
    }

    /// One search, on its own thread: found, kept, and told to whoever
    /// waits.
    fn search(&self) {
        let found = search(&self.scope, self.bounds);
        let searched = Searched { at: now(), cut: found.cut, repositories: found.repositories };
        *self.known.lock().unwrap() = Known { last: Some(searched), searching: false };
        self.keep();
        self.ended.send_modify(|ended| *ended += 1);
    }

    /// Drop repositories found gone since: they aren't read again.
    pub(crate) async fn forget(self: &Arc<Self>, gone: Vec<String>) -> Result<()> {
        if gone.is_empty() {
            return Ok(());
        }
        let forgetting = self.clone();
        let forgotten = tokio::task::spawn_blocking(move || {
            if let Some(last) = &mut forgetting.known.lock().unwrap().last {
                last.repositories.retain(|repository| !gone.contains(repository));
            }
            forgetting.keep();
        });
        forgotten.await.context("forgetting repositories that are gone")
    }

    /// What is known now, written to the state folder; a failure costs
    /// only the next daemon's first answer, so it is logged and no more.
    /// Blocking.
    fn keep(&self) {
        let Some(home) = &self.home else { return };
        let _writing = self.writing.lock().unwrap();
        let Some(last) = self.known.lock().unwrap().last.clone() else { return };
        if let Err(e) = save(home, &Cached { scope: self.scope.clone(), result: last }) {
            log!(self.log, "worktrees: the repositories found aren't kept for the next daemon: {e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktrees::scratch::Scratch;

    fn repositories(scratch: &Scratch, bounds: Bounds) -> Arc<Repositories> {
        let home = scratch.folder("yori/state").parent().unwrap().to_path_buf();
        Repositories::new(Scope::new(scratch.folder("home"), Default::default()), Some(home), bounds, Log::stderr())
    }

    #[tokio::test]
    async fn the_first_ask_waits_for_a_search_and_a_search_cut_at_its_bounds_says_so() {
        let scratch = Scratch::new();
        for n in 0..7 {
            scratch.folder(&format!("home/repo-{n}/.git"));
        }
        let known = repositories(&scratch, Bounds { folders: 50, repositories: 5 });
        let found = known.found().await.unwrap();
        assert_eq!((found.repositories.len(), found.cut), (5, true));
        assert!(found.at > 0);
        // Within its bounds, nothing is cut.
        let known = Repositories::new(
            Scope::new(scratch.folder("home"), Default::default()),
            None,
            Bounds { folders: 50, repositories: 7 },
            Log::stderr(),
        );
        let found = known.found().await.unwrap();
        assert_eq!((found.repositories.len(), found.cut), (7, false));
    }

    #[tokio::test]
    async fn the_next_daemon_answers_from_what_the_last_kept_and_a_repository_forgotten_stays_so() {
        let scratch = Scratch::new();
        let api = scratch.folder("home/api/.git").parent().unwrap().display().to_string();
        let web = scratch.folder("home/web/.git").parent().unwrap().display().to_string();
        let first = repositories(&scratch, Bounds::REAL);
        let found = first.found().await.unwrap();
        assert_eq!(found.repositories, [api.clone(), web.clone()]);
        first.forget(vec![web]).await.unwrap();

        // The next one searches nothing to answer: a repository made since
        // isn't in it, and the one forgotten stays so.
        scratch.folder("home/new/.git");
        let next = repositories(&scratch, Bounds::REAL);
        let kept = next.found().await.unwrap();
        assert_eq!((kept.at, kept.repositories), (found.at, vec![api]));
    }

    #[tokio::test]
    async fn a_search_kept_by_a_clock_ahead_of_this_one_is_old() {
        let scratch = Scratch::new();
        scratch.folder("home/api/.git");
        let ahead = now() + 365 * 24 * 3600 * 1000;
        let scope = Scope::new(scratch.folder("home"), Default::default());
        let result = Searched { at: ahead, cut: false, repositories: vec![] };
        scratch.folder("yori/state");
        save(&scratch.path().join("yori"), &Cached { scope, result }).unwrap();
        let known = repositories(&scratch, Bounds::REAL);
        // Answered from what was kept, and searched again behind it.
        assert_eq!(known.found().await.unwrap().at, ahead);
        let mut ended = known.ended.subscribe();
        let searched = tokio::time::timeout(Duration::from_secs(30), ended.wait_for(|ended| *ended > 0)).await;
        searched.expect("no search was started").unwrap();
        let found = known.found().await.unwrap();
        assert!(found.at < ahead && found.repositories.len() == 1, "{found:?}");
    }

    #[tokio::test]
    async fn a_search_from_before_exclusions_is_never_reused() {
        let scratch = Scratch::new();
        scratch.folder("home/Desktop/api/.git");
        scratch.file("yori/state/worktrees.json", &format!(r#"{{"at":{},"cut":false,"repositories":["old"]}}"#, now()));
        let found = repositories(&scratch, Bounds::REAL).found().await.unwrap();
        assert!(found.repositories.is_empty());
    }

    #[tokio::test]
    async fn a_kept_file_that_cant_be_read_is_searched_for_again() {
        let scratch = Scratch::new();
        scratch.folder("home/api/.git");
        scratch.file("yori/state/worktrees.json", "{ not what was written");
        let found = repositories(&scratch, Bounds::REAL).found().await.unwrap();
        assert_eq!(found.repositories.len(), 1);
    }
}
