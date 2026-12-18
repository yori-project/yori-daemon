//! A machine's git worktrees: the daemon finds the
//! repositories under its home, reads each one's worktrees with git, and
//! removes a linked one when its machine's Owner asks.
//!
//! - **Finding** ([`search`], [`repositories`]): a search of the
//!   home's folders on a thread of its own, kept in memory and in the
//!   state folder; an ask is answered from the last one, and starts the
//!   next when that is over five minutes old.
//! - **Reading** ([`found`], [`listed`], [`read`], [`terminals`]): every answer
//!   reads each repository's worktrees fresh, every repository and worktree at
//!   once but at most [`READ_AT_ONCE`] git processes at a time, never writing:
//!   optional locks are off.
//! - **What is told** ([`cleanable`], [`sizes`], [`size`]): only linked
//!   worktrees, each with its size on disk, measured behind the answers and
//!   told again once known.
//! - **Removing** ([`remove`]): only a linked worktree git lists
//!   now for a repository the daemon found; a main checkout or a bare
//!   repository never.
//!
//! Both requests are an Owner of the machine's only, decided here by the
//! connection's grant, as `Exec` is.

mod born;
mod cleanable;
mod found;
mod generations;
mod git;
mod kept;
mod listed;
mod read;
mod remove;
mod repositories;
#[cfg(test)]
pub(crate) mod scratch;
mod search;
mod size;
mod sizes;
mod terminals;
#[cfg(test)]
mod until;

pub(crate) use generations::Generations;
pub(crate) use kept::Kept;
pub(crate) use remove::Asked;
pub(crate) use repositories::Repositories;
pub(crate) use search::Bounds;
pub(crate) use sizes::Sizes;
use sizes::Wanted;

use crate::{Conn, Daemon, log};
use anyhow::{Context as _, Result, bail};
use futures_util::future::join_all;
use git::Reads;
use listed::{Checkouts, Listed, Root};
use repositories::Searched;
use std::collections::BTreeMap;
use std::path::Path;
use yori_proto::{Repository, ServerMsg};

/// How many git processes one answer's reads run at once.
const READ_AT_ONCE: usize = 4;

impl Daemon {
    /// `Worktrees`: answered on channel 0, here, since a client may be
    /// answered twice.
    pub(crate) async fn worktrees(&self, conn: &Conn, id: u64) -> Result<()> {
        let searched = self.found_for_an_owner(conn, "list").await?;
        // Before anything is read: a removal that ends while this reads
        // is after it.
        let generation = self.worktrees_kept.generations.take();
        let reads = Reads::new(READ_AT_ONCE);
        let mut listed = self.checkouts_of(&reads, searched.repositories).await?;
        let boundaries = terminals::boundaries(&listed);
        let scope = &self.worktrees_kept.repositories.scope;
        for repository in &mut listed {
            repository.linked.retain(|link| !scope.excluded(Path::new(&link.path)));
        }
        let mut repositories = join_all(listed.into_iter().map(|checkouts| read::repository(&reads, checkouts))).await;
        let working = self.terminals_working();
        let placing = tokio::task::spawn_blocking(move || {
            terminals::place(working, &mut repositories, &boundaries);
            repositories
        });
        let repositories = placing.await.context("placing terminals in worktrees")?;
        let list = List { id, searched_at: searched.at, cut: searched.cut, generation };
        self.answer_cleanable(conn, list, repositories).await
    }

    /// Answer with `listed`'s linked worktrees, each with the size known
    /// of it. When any has none yet, the same list is sent once more, under the same
    /// id, once each is measured or can't be: nothing is asked again.
    async fn answer_cleanable(&self, conn: &Conn, list: List, listed: Vec<Repository>) -> Result<()> {
        let asked = cleanable::asked(&listed);
        let mut repositories = cleanable::only_linked(listed);
        let known = self.worktrees_kept.sizes.of(asked.clone()).await?;
        let unsized_yet = cleanable::sized(&mut repositories, &known);
        let lacking: Vec<Wanted> =
            asked.worktrees.into_iter().filter(|wanted| unsized_yet.contains(&wanted.folder)).collect();
        conn.out.send((0, list.of(repositories.clone()))).await?;
        if lacking.is_empty() {
            return Ok(());
        }
        // Only now, with the first answer queued: however soon they are
        // measured, the second comes after it.
        let out = conn.out.clone();
        self.worktrees_kept.sizes.tell_once_measured(lacking, move |measured| async move {
            cleanable::sized(&mut repositories, &measured);
            // Its connection may have gone meanwhile.
            let _ = out.send((0, list.of(repositories))).await;
        });
        Ok(())
    }

    /// `RemoveWorktree`: answered on channel 0.
    pub(crate) async fn remove_worktree(&self, conn: &Conn, id: u64, path: &str, asked: Asked) -> Result<ServerMsg> {
        let searched = self.found_for_an_owner(conn, "remove").await?;
        if self.worktrees_kept.repositories.scope.excluded(Path::new(path)) {
            bail!("{path} is excluded from worktree discovery");
        }
        let reads = Reads::new(READ_AT_ONCE);
        // Where git lists nothing at the path (its folder is gone), it
        // may still be a worktree of a repository found: each is asked.
        let listed = match repository_at(&reads, &searched.repositories, path).await? {
            Some(checkouts) => vec![checkouts],
            None => self.checkouts_of(&reads, searched.repositories).await?,
        };
        let (root, worktree) = linked_at(&listed, path)?;
        let branch = remove::remove(Path::new(root.path()), worktree, asked).await?;
        self.worktrees_kept.sizes.forget(path).await?;
        // Once it is removed: only a list begun after this shows it gone
        // for certain.
        let generation = self.worktrees_kept.generations.take_for_a_removal().await?;
        Ok(ServerMsg::WorktreeRemoved { id, branch, generation })
    }

    /// What the last search found, for a request to `ask` (list, remove)
    /// worktrees: an Owner of the machine's only, and none while the
    /// daemon hands over.
    async fn found_for_an_owner(&self, conn: &Conn, ask: &str) -> Result<Searched> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can {ask} worktrees");
        }
        self.not_handing_over()?;
        self.worktrees_kept.repositories.found().await
    }

    /// Git's list of worktrees for each repository the search `found`, by
    /// main checkout (or bare repository): two folders found that are
    /// checkouts of one repository (a linked worktree under the home is
    /// found too) are one repository, asked about once. A folder that
    /// holds no `.git` any more is forgotten.
    async fn checkouts_of(&self, reads: &Reads, found: Vec<String>) -> Result<Vec<Checkouts>> {
        let sorted =
            tokio::task::spawn_blocking(move || found::sort(found)).await.context("sorting the folders found")?;
        let asked = sorted.one_of_each.iter().map(|folder| listed::checkouts(reads, Path::new(folder)));
        let mut by_root = BTreeMap::new();
        for checkouts in join_all(asked).await {
            match checkouts {
                // By root still: two folders whose `.git` couldn't be
                // followed to one repository are told to be one by git.
                Ok(Some(checkouts)) => drop(by_root.insert(checkouts.root.path().to_string(), checkouts)),
                // Something that isn't a repository.
                Ok(None) => {}
                // Without a git that can list, nothing can be: said, never
                // an empty list.
                Err(e) if e.is::<git::CantRun>() => return Err(e),
                // Left out of this answer: the next ask lists it again.
                Err(e) => log!(self.config.log, "worktrees: a repository wasn't listed: {e:#}"),
            }
        }
        self.worktrees_kept.repositories.forget(sorted.gone).await?;
        Ok(by_root.into_values().collect())
    }

    /// Every running terminal with the folder its listing says.
    fn terminals_working(&self) -> Vec<terminals::Working> {
        let running = self.sessions.lock().unwrap().running();
        let working =
            running.iter().filter_map(|t| Some(terminals::Working { terminal: t.id(), folder: t.folder()?.into() }));
        working.collect()
    }
}

/// A `WorktreeList` but for its repositories: what both answers to one
/// ask share.
#[derive(Clone, Copy)]
struct List {
    id: u64,
    searched_at: u64,
    cut: bool,
    generation: u64,
}

impl List {
    /// The answer with `repositories`, as the daemon's clock is now.
    fn of(self, repositories: Vec<Repository>) -> ServerMsg {
        let List { id, searched_at, cut, generation } = self;
        ServerMsg::WorktreeList { id, searched_at, cut, now: repositories::now(), generation, repositories }
    }
}

/// The repository git lists `path` as a folder of, when it is one the
/// search found a folder of: what one removal is checked against,
/// without asking about every other repository. `None` when git lists
/// nothing there, or a repository the daemon never found.
async fn repository_at(reads: &Reads, found: &[String], path: &str) -> Result<Option<Checkouts>> {
    let checkouts = match listed::checkouts(reads, Path::new(path)).await {
        Ok(checkouts) => checkouts,
        Err(e) if e.is::<git::CantRun>() => return Err(e),
        Err(_) => None,
    };
    Ok(checkouts.filter(|checkouts| checkouts.folders().any(|folder| found.iter().any(|known| known == folder))))
}

/// The linked worktree at `path`, with what it is a worktree of: what a
/// removal may name.
fn linked_at<'a>(listed: &'a [Checkouts], path: &str) -> Result<(&'a Root, &'a Listed)> {
    match listed.iter().map(|checkouts| &checkouts.root).find(|root| root.path() == path) {
        Some(Root::Main(_)) => bail!("{path} is a repository's main checkout: only a linked worktree can be removed"),
        Some(Root::Bare(_)) => bail!("{path} is a bare repository: only a linked worktree can be removed"),
        None => {}
    }
    let linked = listed.iter().find_map(|checkouts| {
        let worktree = checkouts.linked.iter().find(|linked| linked.path == path)?;
        Some((&checkouts.root, worktree))
    });
    linked.with_context(|| format!("{path} isn't a linked worktree this machine lists"))
}
