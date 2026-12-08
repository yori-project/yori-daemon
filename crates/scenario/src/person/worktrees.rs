//! A person asking a machine's daemon for its git worktrees, and to
//! remove one (S-115, S-117, S-118; their sizes,
//! S-121, are `worktree_sizes`). Protocol people only: the daemon decides
//! both by their grant, so anyone but an Owner of the machine is refused,
//! and it lists them only what can be cleaned up: linked worktrees, under
//! their repositories. Worktrees are named by their path from the
//! machine's home. The repositories a worktree story needs are set up by
//! running git in the machine's home (`sets_up_repositories`), whatever
//! kind of person runs it.

use super::{Person, Terminal};
use crate::Machine;
use crate::client::{self, Reply};
use crate::wait::{CHECK_TIMEOUT, Expect, poll};
use anyhow::{Context as _, Result, anyhow, bail};
use std::time::Duration;
use yori_proto::{
    AgainstDefault, BranchOutcome, ClientMsg, ComparedWith, Head, Repository, ServerMsg, Worktree, WorktreeFacts,
    WorktreeState,
};

/// What a worktree's row must say.
#[derive(Debug, Clone, Copy)]
pub struct Shows<'a> {
    /// The branch it is on.
    pub branch: &'a str,
    /// The default branch it is compared with, at their merge base.
    pub compared_with: &'a str,
    /// How far it is from it.
    pub against: AgainstDefault,
    /// How many changes aren't committed.
    pub uncommitted: u32,
}

/// What a removal is asked to do besides removing the worktree.
#[derive(Debug, Clone, Copy, Default)]
pub struct Removal {
    /// Remove it though git refused: its uncommitted changes go.
    pub force: bool,
    /// Then delete its branch, if merged.
    pub delete_branch: bool,
}

/// How far back a commit made during a run may say it was made.
const JUST_NOW: Duration = Duration::from_secs(3600);

/// Git as the worktree stories' people run it: no one's own settings
/// (their home is the machine's scratch home), `main` the first branch.
const GIT: &str = "G='git -c user.name=Alice -c user.email=alice@example.com -c init.defaultBranch=main'";

/// The path of `path` (from `machine`'s home) as its daemon tells it.
pub(super) fn at(machine: &Machine, path: &str) -> Result<String> {
    let home = std::fs::canonicalize(machine.home()).context("the machine's home")?;
    Ok(home.join(path).display().to_string())
}

fn find<'a>(repositories: &'a [Repository], path: &str) -> Option<(&'a Repository, &'a Worktree)> {
    repositories.iter().find_map(|r| Some((r, r.worktrees.iter().find(|w| w.path == path)?)))
}

/// Each repository with its worktrees' paths, for failure messages.
pub(super) fn describe(repositories: &[Repository]) -> String {
    if repositories.is_empty() {
        return "  no repositories\n".into();
    }
    let rows = repositories.iter().flat_map(|r| r.worktrees.iter().map(|w| format!("  {w:?}\n")));
    rows.collect()
}

// Steps.
impl Person {
    /// Set up repositories for a worktree story: run `script` with `sh -e`
    /// in `machine`'s home, with `$G` the git to use (no one's own
    /// settings, `main` the first branch), and see it exit with 0. Fails
    /// if refused or if any line of it fails.
    pub async fn sets_up_repositories(&self, machine: &Machine, script: &str) -> Result<()> {
        let run = self.runs(machine, &["sh", "-c", &format!("set -e\n{GIT}\n{script}")]).await?;
        self.sees_it_exit_with(&run, 0).await?;
        Ok(())
    }

    /// Ask `machine`'s daemon for its worktrees: the repositories it
    /// lists. Fails if refused.
    pub async fn lists_worktrees(&self, machine: &Machine) -> Result<Vec<Repository>> {
        self.step(format!("lists the worktrees on {}", machine.name()), self.worktrees_of(machine)).await
    }

    /// Ask for `machine`'s worktrees without expecting it to work; follow
    /// with `is_refused`.
    pub async fn tries_to_list_worktrees(&self, machine: &Machine) -> Result<()> {
        self.step(format!("tries to list the worktrees on {}", machine.name()), async {
            let c = self.protocol()?;
            self.begin_step();
            c.send_request(|id| ClientMsg::Worktrees { id })?;
            Ok(())
        })
        .await
    }

    /// Remove the worktree at `path` on `machine`: what became of its
    /// branch. Fails if refused.
    pub async fn removes_worktree(&self, machine: &Machine, path: &str, removal: Removal) -> Result<BranchOutcome> {
        let what = format!("cleans up the worktree {path} on {} ({removal:?})", machine.name());
        self.step(what, async {
            let c = self.client_on(machine)?;
            let ask = remove(at(machine, path)?, removal);
            self.begin_step();
            match c.request(ask, CHECK_TIMEOUT).await? {
                Some(Reply::Answer(answer)) => match *answer {
                    ServerMsg::WorktreeRemoved { branch, generation, .. } => {
                        // The daemon's own word that the next list was
                        // read after it.
                        let next = self.list_of(machine).await?;
                        if next.generation <= generation {
                            bail!("a list asked for after removing {path} isn't said to be after it");
                        }
                        Ok(branch)
                    }
                    other => bail!("{self}'s removal of {path} was answered {other:?}"),
                },
                Some(Reply::Error(e)) => bail!("{self} couldn't remove {path}: {e}"),
                Some(other) => bail!("{self}'s removal of {path} was answered {other:?}"),
                None => bail!("{self}'s removal of {path} wasn't answered within {}", client::secs(CHECK_TIMEOUT)),
            }
        })
        .await
    }

    /// Ask to remove the worktree at `path` without expecting it to work;
    /// follow with `is_refused`.
    pub async fn tries_to_remove_worktree(&self, machine: &Machine, path: &str, removal: Removal) -> Result<()> {
        let what = format!("tries to clean up the worktree {path} on {} ({removal:?})", machine.name());
        self.step(what, async {
            let c = self.protocol()?;
            let ask = remove(at(machine, path)?, removal);
            self.begin_step();
            c.send_request(ask)?;
            Ok(())
        })
        .await
    }

    async fn worktrees_of(&self, machine: &Machine) -> Result<Vec<Repository>> {
        Ok(self.list_of(machine).await?.repositories)
    }

    async fn list_of(&self, machine: &Machine) -> Result<List> {
        let c = self.client_on(machine)?;
        self.begin_step();
        match c.request(|id| ClientMsg::Worktrees { id }, CHECK_TIMEOUT).await? {
            Some(Reply::Answer(answer)) => match *answer {
                ServerMsg::WorktreeList { now, generation, repositories, .. } => {
                    Ok(List { now, generation, repositories })
                }
                other => bail!("{self}'s ask for the worktrees was answered {other:?}"),
            },
            Some(Reply::Error(e)) => bail!("{self} couldn't list the worktrees: {e}"),
            Some(other) => bail!("{self}'s ask for the worktrees was answered {other:?}"),
            None => bail!("{self} got no list of worktrees within {}", client::secs(CHECK_TIMEOUT)),
        }
    }
}

/// A `WorktreeList`, with the daemon's clock and generation as it
/// answered.
struct List {
    now: u64,
    generation: u64,
    repositories: Vec<Repository>,
}

impl Person {
    /// The id `machine`'s daemon lists `t` under, asked for now.
    async fn id_listed_for(&self, machine: &Machine, t: &Terminal) -> Result<u64> {
        let c = self.client_on(machine)?;
        let subscribe = |id| ClientMsg::Subscribe { id, session: None, after: None };
        let Some(Reply::Snapshot(sessions)) = c.request(subscribe, CHECK_TIMEOUT).await? else {
            bail!("{self} wasn't listed the sessions on {}", machine.name());
        };
        let (session, which) = t.address.split_once('/').with_context(|| format!("{t}'s address"))?;
        let terminals = sessions.iter().filter(|s| s.name == session).flat_map(|s| &s.terminals);
        let listed = terminals.into_iter().find(|t| t.number.to_string() == which || t.name.as_deref() == Some(which));
        listed.map(|t| t.id).with_context(|| format!("{} doesn't list {t}", machine.name()))
    }
}

/// The worktree `w`, listed at `path`, is a linked one read as `shows`:
/// when it was last committed to.
fn read_as(w: &Worktree, path: &str, shows: Shows<'_>) -> Result<Option<u64>> {
    let WorktreeState::Read(WorktreeFacts { last_commit_at, compared_with, uncommitted }) = &w.state else {
        bail!("{path} wasn't read: {w:?}");
    };
    let ComparedWith::MergeBase { branch: base, commit, counts } = compared_with else {
        bail!("{path} wasn't compared with a default branch: {w:?}");
    };
    let facts = (&w.head, *counts, *uncommitted);
    if w.main || w.gone || facts != (&Head::Branch(shows.branch.into()), shows.against, shows.uncommitted) {
        bail!("{path} is listed otherwise: {w:?}");
    }
    if base != shows.compared_with || commit.len() < 40 {
        bail!("{path} isn't compared with a commit on {}: {w:?}", shows.compared_with);
    }
    Ok(*last_commit_at)
}

/// `w` was last committed to, and made, within [`JUST_NOW`] before `now`,
/// the daemon's own clock, as an age is told. A file system that keeps
/// no birth time says no made time.
fn is_of_this_run(w: &Worktree, last_commit_at: Option<u64>, now: u64) -> bool {
    let just_now = |at: u64| (now.saturating_sub(JUST_NOW.as_millis() as u64)..=now).contains(&at);
    last_commit_at.is_some_and(just_now) && w.made_at.is_none_or(just_now)
}

fn remove(path: String, removal: Removal) -> impl FnOnce(u64) -> ClientMsg {
    move |id| ClientMsg::RemoveWorktree { id, path, force: removal.force, delete_branch: removal.delete_branch }
}

// Expectations.
impl Person {
    /// The repository at `path` (its main checkout's folder) is listed,
    /// which it is only while it has a linked worktree, its worktrees
    /// compared with `default_branch`: asked for again until it is (a
    /// repository made since the daemon's last search shows after its
    /// next).
    pub fn sees_repository(&self, machine: &Machine, path: &str, default_branch: &str) -> Expect<'_> {
        let (machine, path, default_branch) = (machine.clone(), path.to_string(), default_branch.to_string());
        let what = format!("sees the repository {path} listed, compared with {default_branch}");
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let full = at(&machine, &path)?;
            let look = || async {
                let listed = self.worktrees_of(&machine).await.map_err(|e| format!("{e:#}"))?;
                let heads = |r: &&Repository| r.path == full && r.default_branch.as_deref() == Some(&default_branch);
                // Never with its own main checkout among its worktrees.
                let shown = listed.iter().find(heads).filter(|r| r.worktrees.iter().all(|w| !w.main && w.path != full));
                shown.map(|_| ()).ok_or_else(|| describe(&listed))
            };
            let shown = poll(within, look).await;
            shown.map_err(|last| {
                anyhow!("expected: {self} {what}\nstill not so after {}; listed:\n{last}", client::secs(within))
            })
        })
    }

    /// The linked worktree at `path` is listed as `shows`, made and last
    /// committed to just now.
    pub async fn sees_worktree(&self, machine: &Machine, path: &str, shows: Shows<'_>) -> Result<()> {
        self.step(format!("sees the worktree {path} listed: {shows:?}"), async {
            let List { now, repositories: listed, .. } = self.list_of(machine).await?;
            let full = at(machine, path)?;
            let Some((_, w)) = find(&listed, &full) else { bail!("{path} isn't listed:\n{}", describe(&listed)) };
            let last_commit_at = read_as(w, path, shows)?;
            if !is_of_this_run(w, last_commit_at, now) {
                bail!("{path}'s times aren't of this run: {w:?}");
            }
            Ok(())
        })
        .await
    }

    /// The worktree at `path` is listed with `t` working in it.
    pub async fn sees_terminal_working_in(&self, machine: &Machine, t: &Terminal, path: &str) -> Result<()> {
        self.step(format!("sees {t} listed as working in the worktree {path}"), async {
            let id = self.id_listed_for(machine, t).await?;
            let listed = self.worktrees_of(machine).await?;
            match find(&listed, &at(machine, path)?) {
                Some((_, w)) if w.terminals == [id] => Ok(()),
                _ => bail!("{path} isn't listed with only {t} ({id:016x}) working there:\n{}", describe(&listed)),
            }
        })
        .await
    }

    /// Nothing is listed of the repository at `path`: neither it nor its
    /// main checkout, since it has no linked worktree.
    pub async fn sees_no_repository(&self, machine: &Machine, path: &str) -> Result<()> {
        self.step(format!("sees nothing listed of the repository {path}"), async {
            let listed = self.worktrees_of(machine).await?;
            let full = at(machine, path)?;
            if listed.iter().any(|r| r.path == full) || find(&listed, &full).is_some() {
                bail!("{path} is listed:\n{}", describe(&listed));
            }
            Ok(())
        })
        .await
    }

    /// No worktree is listed at `path` (any more).
    pub async fn sees_no_worktree(&self, machine: &Machine, path: &str) -> Result<()> {
        self.step(format!("sees no worktree {path} listed"), async {
            let listed = self.worktrees_of(machine).await?;
            match find(&listed, &at(machine, path)?) {
                Some((_, w)) => bail!("{path} is still listed: {w:?}"),
                None => Ok(()),
            }
        })
        .await
    }
}
