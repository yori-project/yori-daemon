//! A machine's worktrees, each way: listing them, and removing one. What a
//! worktree has checked out, what reading it gave, what it was compared
//! with and what became of a removed one's branch are each a `oneof`: one
//! that arrives unset, or a case this build doesn't know, refuses the
//! message, since a worktree read wrongly could be removed wrongly.

use super::areas::{Area, Taken};
use super::checked::required;
use crate::utf8_bytes::text_of_bytes;
use crate::wire::yori::client::m1 as wire;
use crate::{
    AgainstDefault, BranchOutcome, ClientMsg, ComparedWith, Head, Repository, ServerMsg, Worktree, WorktreeFacts,
    WorktreeState,
};
use anyhow::Result;
use wire::branch_outcome::Outcome;
use wire::compared_with::With;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;
use wire::worktree_head::Head as HeadCase;
use wire::worktree_state::State;

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries {
        requests: &["Worktrees", "RemoveWorktree"],
        to_clients: &["WorktreeList", "WorktreeRemoved"],
    },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    Taken::Mine(match case {
        ToDaemon::Worktrees(_) => Ok(ClientMsg::Worktrees { id }),
        ToDaemon::RemoveWorktree(r) => text_of_bytes("the worktree's path", r.path)
            .map(|path| ClientMsg::RemoveWorktree { id, path, force: r.force, delete_branch: r.delete_branch }),
        other => return Taken::Not(other),
    })
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::Worktrees { .. } => ToDaemon::Worktrees(wire::Worktrees {}),
        ClientMsg::RemoveWorktree { path, force, delete_branch, .. } => {
            ToDaemon::RemoveWorktree(wire::RemoveWorktree {
                path: path.clone().into_bytes(),
                force: *force,
                delete_branch: *delete_branch,
            })
        }
        _ => return None,
    })
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::WorktreeList(l) => {
            l.repositories.into_iter().map(repository_of).collect::<Result<_>>().map(|repositories| {
                ServerMsg::WorktreeList {
                    id,
                    searched_at: l.searched_at,
                    cut: l.cut,
                    now: l.now,
                    generation: l.generation,
                    repositories,
                }
            })
        }
        FromDaemon::WorktreeRemoved(r) => branch_outcome_of(r.branch).map(|branch| ServerMsg::WorktreeRemoved {
            id,
            branch,
            generation: r.generation,
        }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn repository_of(r: wire::Repository) -> Result<Repository> {
    Ok(Repository {
        path: text_of_bytes("the repository's path", r.path)?,
        bare: r.bare,
        default_branch: r.default_branch,
        worktrees: r.worktrees.into_iter().map(worktree_of).collect::<Result<_>>()?,
    })
}

fn worktree_of(w: wire::Worktree) -> Result<Worktree> {
    let head = match required("what the worktree has checked out", w.head.and_then(|h| h.head))? {
        HeadCase::Branch(branch) => Head::Branch(branch),
        HeadCase::Detached(commit) => Head::Detached(commit),
    };
    Ok(Worktree {
        path: text_of_bytes("the worktree's path", w.path)?,
        main: w.main,
        head,
        locked: w.locked,
        gone: w.gone,
        made_at: w.made_at,
        state: state_of(w.state)?,
        terminals: w.terminals,
        size: w.size,
    })
}

fn state_of(state: Option<wire::WorktreeState>) -> Result<WorktreeState> {
    Ok(match required("what reading the worktree gave", state.and_then(|s| s.state))? {
        State::Read(f) => WorktreeState::Read(WorktreeFacts {
            last_commit_at: f.last_commit_at,
            compared_with: compared_with_of(f.compared_with)?,
            uncommitted: f.uncommitted,
        }),
        State::Unreadable(reason) => WorktreeState::Unreadable { reason },
    })
}

fn compared_with_of(with: Option<wire::ComparedWith>) -> Result<ComparedWith> {
    Ok(match required("what the worktree was compared with", with.and_then(|w| w.with))? {
        With::MergeBase(m) => {
            let c = required("the counts against the default branch", m.counts)?;
            let counts = AgainstDefault {
                ahead: c.ahead,
                behind: c.behind,
                files_changed: c.files_changed,
                insertions: c.insertions,
                deletions: c.deletions,
            };
            ComparedWith::MergeBase { branch: m.branch, commit: m.commit, counts }
        }
        With::Head(_) => ComparedWith::Head,
        With::Nothing(_) => ComparedWith::Nothing,
    })
}

fn branch_outcome_of(outcome: Option<wire::BranchOutcome>) -> Result<BranchOutcome> {
    Ok(match required("what became of the branch", outcome.and_then(|o| o.outcome))? {
        Outcome::NotAsked(_) => BranchOutcome::NotAsked,
        Outcome::Deleted(branch) => BranchOutcome::Deleted { branch },
        Outcome::Kept(k) => BranchOutcome::Kept { branch: k.branch, reason: k.reason },
    })
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::WorktreeList { searched_at, cut, now, generation, repositories, .. } => {
            FromDaemon::WorktreeList(wire::WorktreeList {
                searched_at: *searched_at,
                cut: *cut,
                now: *now,
                generation: *generation,
                repositories: repositories.iter().map(wire_repository).collect(),
            })
        }
        ServerMsg::WorktreeRemoved { branch, generation, .. } => FromDaemon::WorktreeRemoved(wire::WorktreeRemoved {
            branch: Some(wire_branch_outcome(branch)),
            generation: *generation,
        }),
        _ => return None,
    })
}

fn wire_repository(r: &Repository) -> wire::Repository {
    wire::Repository {
        path: r.path.clone().into_bytes(),
        bare: r.bare,
        default_branch: r.default_branch.clone(),
        worktrees: r.worktrees.iter().map(wire_worktree).collect(),
    }
}

fn wire_worktree(w: &Worktree) -> wire::Worktree {
    let head = match &w.head {
        Head::Branch(branch) => HeadCase::Branch(branch.clone()),
        Head::Detached(commit) => HeadCase::Detached(commit.clone()),
    };
    wire::Worktree {
        path: w.path.clone().into_bytes(),
        main: w.main,
        head: Some(wire::WorktreeHead { head: Some(head) }),
        locked: w.locked,
        gone: w.gone,
        made_at: w.made_at,
        state: Some(wire_state(&w.state)),
        terminals: w.terminals.clone(),
        size: w.size,
    }
}

fn wire_state(state: &WorktreeState) -> wire::WorktreeState {
    let state = match state {
        WorktreeState::Read(f) => State::Read(wire::WorktreeFacts {
            last_commit_at: f.last_commit_at,
            compared_with: Some(wire_compared_with(&f.compared_with)),
            uncommitted: f.uncommitted,
        }),
        WorktreeState::Unreadable { reason } => State::Unreadable(reason.clone()),
    };
    wire::WorktreeState { state: Some(state) }
}

fn wire_compared_with(with: &ComparedWith) -> wire::ComparedWith {
    let with = match with {
        ComparedWith::MergeBase { branch, commit, counts: c } => With::MergeBase(wire::compared_with::MergeBase {
            branch: branch.clone(),
            commit: commit.clone(),
            counts: Some(wire::AgainstDefault {
                ahead: c.ahead,
                behind: c.behind,
                files_changed: c.files_changed,
                insertions: c.insertions,
                deletions: c.deletions,
            }),
        }),
        ComparedWith::Head => With::Head(wire::Nothing {}),
        ComparedWith::Nothing => With::Nothing(wire::Nothing {}),
    };
    wire::ComparedWith { with: Some(with) }
}

fn wire_branch_outcome(outcome: &BranchOutcome) -> wire::BranchOutcome {
    let outcome = match outcome {
        BranchOutcome::NotAsked => Outcome::NotAsked(wire::Nothing {}),
        BranchOutcome::Deleted { branch } => Outcome::Deleted(branch.clone()),
        BranchOutcome::Kept { branch, reason } => {
            Outcome::Kept(wire::branch_outcome::Kept { branch: branch.clone(), reason: reason.clone() })
        }
    };
    wire::BranchOutcome { outcome: Some(outcome) }
}
