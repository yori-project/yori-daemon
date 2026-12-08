//! Listing a machine's worktrees and removing one (`Worktrees` and
//! `RemoveWorktree`): each a request and its
//! answer on channel 0, asked only of a daemon that says
//! `"worktree-sizes"` (protocol 35): it lists only what can be cleaned up,
//! with each worktree's size on disk, and answers one `Worktrees` a second
//! time once the sizes its first answer lacked are measured.

use super::Core;
use super::link::{Link, Waiter};
use crate::worktrees::{
    AgainstDefault, BranchOutcome, ComparedWith, DiskSize, Facts, Generation, Head, Removal, Removed, Repository,
    State, Worktree, Worktrees,
};
use crate::{Error, Feature, TerminalId};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::oneshot;
use yori_proto::{self as proto, ClientMsg, ServerMsg};

/// What a daemon from before the worktrees is said to lack: it is never
/// asked.
const TOO_OLD: &str = "that machine's yori is too old to list worktrees: update it";

impl Core {
    /// `Worktrees`: every linked worktree of the repositories the daemon
    /// found under its home, each one's facts read now and its size on
    /// disk where the daemon has measured it; and the same list once
    /// more, once it has measured the rest.
    pub async fn worktrees(&self) -> Result<Listed, Error> {
        self.needs_worktrees()?;
        let link = self.current()?;
        let id = self.id();
        let (first, list) = oneshot::channel();
        let (again, measured) = oneshot::channel();
        link.waiting.lock().unwrap().insert(id, Waiter::Worktrees(Waiting { first, again }));
        if let Err(e) = link.send(0, &ClientMsg::Worktrees { id }).await {
            link.waiting.lock().unwrap().remove(&id);
            return Err(self.after_close(e));
        }
        match list.await {
            Ok(ServerMsg::Error { message, .. }) => Err(Error::Refused(message)),
            Ok(answer) => Ok(Listed { list: listed(answer, DiskSize::Measuring)?, measured: Measured(measured) }),
            Err(_) => Err(self.after_close(Error::Disconnected)),
        }
    }

    /// `RemoveWorktree`: the linked worktree at `path` goes: what became
    /// of its branch, and where the removal comes among the lists.
    /// Refused in git's words, with nothing changed:
    /// [`Error::Refused`] is only ever the daemon's own answer; a daemon
    /// never asked (too old, a path that isn't UTF-8) or an answer that
    /// isn't one is [`Error::NotAnswered`].
    pub async fn remove_worktree(&self, path: &Path, removal: Removal) -> Result<Removed, Error> {
        self.needs_worktrees()?;
        let path = super::files::wire_path(path)?;
        let Removal { force, delete_branch } = removal;
        match self.ask(|id| ClientMsg::RemoveWorktree { id, path, force, delete_branch }).await? {
            ServerMsg::WorktreeRemoved { branch, generation, .. } => {
                Ok(Removed { branch: branch_outcome(branch), generation: Generation::new(generation) })
            }
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    fn needs_worktrees(&self) -> Result<(), Error> {
        if self.can(Feature::Worktrees) { Ok(()) } else { Err(Error::NotAnswered(TOO_OLD.into())) }
    }
}

/// What [`crate::Client::worktrees`] gives.
#[derive(Debug)]
pub struct Listed {
    /// The list as the daemon answered at once: a worktree it hasn't
    /// measured yet is [`DiskSize::Measuring`].
    pub list: Worktrees,
    /// The same list once more, when the daemon is measuring any of it.
    pub measured: Measured,
}

/// A list's second coming: the daemon sends it by itself once it has
/// measured every worktree its first answer gave no size for, or can't.
/// It is the last word on that list: a worktree still without a size in
/// it is [`DiskSize::Unknown`], never measuring. Nothing is asked again, and
/// nothing here waits a set time or looks again (D27).
#[derive(Debug)]
pub struct Measured(oneshot::Receiver<ServerMsg>);

impl Measured {
    /// The list with the sizes measured since. `None` when none is
    /// coming: nothing in the first was being measured
    /// ([`Worktrees::is_measuring`]), or the connection it was asked on
    /// has ended.
    pub async fn list(self) -> Option<Worktrees> {
        listed(self.0.await.ok()?, DiskSize::Unknown).ok()
    }
}

/// Who waits for a `Worktrees`' answers.
pub(super) struct Waiting {
    first: oneshot::Sender<ServerMsg>,
    again: oneshot::Sender<ServerMsg>,
}

impl Waiting {
    /// The first answer to request `id` came on `link`: a list that lacks
    /// a size is followed by one more under the same id, which is waited
    /// for from now, before anyone hears of the first.
    pub(super) fn answered(self, link: &Arc<Link>, id: u64, msg: ServerMsg) {
        let comes_again = matches!(&msg, ServerMsg::WorktreeList { repositories, .. } if lacks_a_size(repositories));
        if comes_again {
            link.waiting.lock().unwrap().insert(id, Waiter::Answer(self.again));
        }
        let _ = self.first.send(msg);
    }
}

/// The rule both sides share (protocol.md, "A machine's worktrees"): a
/// list in which any worktree has no size comes once more.
fn lacks_a_size(repositories: &[proto::Repository]) -> bool {
    repositories.iter().flat_map(|repository| &repository.worktrees).any(|worktree| worktree.size.is_none())
}

/// The list in `answer`, a worktree sent without a size being `unmeasured`:
/// still measured in a first answer, unknown for good in a second.
fn listed(answer: ServerMsg, unmeasured: DiskSize) -> Result<Worktrees, Error> {
    match answer {
        ServerMsg::WorktreeList { searched_at, cut, now, generation, repositories, .. } => Ok(Worktrees {
            searched_at,
            cut,
            now,
            generation: Generation::new(generation),
            repositories: repositories.into_iter().map(|r| repository(r, unmeasured)).collect(),
        }),
        other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
    }
}

fn repository(r: proto::Repository, unmeasured: DiskSize) -> Repository {
    Repository {
        path: PathBuf::from(r.path),
        bare: r.bare,
        default_branch: r.default_branch,
        worktrees: r.worktrees.into_iter().map(|w| worktree(w, unmeasured)).collect(),
    }
}

fn worktree(w: proto::Worktree, unmeasured: DiskSize) -> Worktree {
    Worktree {
        path: PathBuf::from(w.path),
        head: match w.head {
            proto::Head::Branch(branch) => Head::Branch(branch),
            proto::Head::Detached(commit) => Head::Detached(commit),
        },
        locked: w.locked,
        gone: w.gone,
        made_at: w.made_at,
        state: match w.state {
            proto::WorktreeState::Read(facts) => State::Read(read(facts)),
            proto::WorktreeState::Unreadable { reason } => State::Unreadable { reason },
        },
        terminals: w.terminals.into_iter().map(|id| TerminalId::new(proto::id_address(id))).collect(),
        size: w.size.map_or(unmeasured, DiskSize::Known),
    }
}

fn read(facts: proto::WorktreeFacts) -> Facts {
    Facts {
        last_commit_at: facts.last_commit_at,
        compared_with: match facts.compared_with {
            proto::ComparedWith::MergeBase { branch, commit, counts } => ComparedWith::MergeBase {
                branch,
                commit,
                counts: AgainstDefault {
                    ahead: counts.ahead,
                    behind: counts.behind,
                    files_changed: counts.files_changed,
                    insertions: counts.insertions,
                    deletions: counts.deletions,
                },
            },
            proto::ComparedWith::Head => ComparedWith::Head,
            proto::ComparedWith::Nothing => ComparedWith::Nothing,
        },
        uncommitted: facts.uncommitted,
    }
}

fn branch_outcome(branch: proto::BranchOutcome) -> BranchOutcome {
    match branch {
        proto::BranchOutcome::NotAsked => BranchOutcome::NotAsked,
        proto::BranchOutcome::Deleted { branch } => BranchOutcome::Deleted { branch },
        proto::BranchOutcome::Kept { branch, reason } => BranchOutcome::Kept { branch, reason },
    }
}
