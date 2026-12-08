//! One git menu action: what the "⋯" menu and the sync button
//! of a changes view run. Each is one exec on the repository's machine, as
//! every changes view write is, and none is ever forced.

use super::branch::BranchChange;
use super::last_commit::LastCommit;
use super::remote::Remote;
use super::stash::Stash;
use crate::{Exec, ExecOutput};
use std::path::Path;

/// A git menu action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Pull, push, publish or fetch.
    Remote(Remote),
    /// Stash, or apply, pop or drop a stash.
    Stash(Stash),
    /// Rename or delete a branch, or merge one into the current.
    Branch(BranchChange),
    /// Amend or undo the last commit.
    LastCommit(LastCommit),
}

impl Action {
    /// Its exec in the repository at `root` (absolute, on that machine),
    /// or why it can't be run at all.
    pub fn exec(&self, root: &Path) -> Result<Exec, String> {
        match self {
            Action::Remote(remote) => remote.exec(root),
            Action::Stash(stash) => stash.exec(root),
            Action::Branch(change) => change.exec(root),
            Action::LastCommit(change) => change.exec(root),
        }
    }

    /// How its exec ended: what the changes view needs back (an amended
    /// commit's short id, an undone commit's message, else nothing), or
    /// why it didn't happen.
    pub fn parse(&self, out: &ExecOutput) -> Result<String, String> {
        match self {
            Action::Remote(remote) => remote.parse(out),
            Action::Stash(stash) => stash.parse(out),
            Action::Branch(change) => change.parse(out),
            Action::LastCommit(change) => change.parse(out),
        }
    }

    /// The same git command for a terminal ("Run in a terminal"):
    /// `Some` for pull, push, publish, fetch and merge only, and only for
    /// one its exec would run.
    pub fn terminal_argv(&self) -> Option<Vec<String>> {
        match self {
            Action::Remote(remote) => remote.terminal_argv(),
            Action::Branch(change) => change.terminal_argv(),
            Action::Stash(_) | Action::LastCommit(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::changes::Write;
    use crate::git::scratch::output;

    #[test]
    fn action_runs_as_a_write_and_only_remote_ones_and_merge_go_to_a_terminal() {
        let root = Path::new("/home/me/api");
        let actions = [
            Action::Remote(Remote::Fetch),
            Action::Stash(Stash::Drop(2)),
            Action::Branch(BranchChange::Merge("main".into())),
            Action::LastCommit(LastCommit::Undo),
        ];
        for action in &actions {
            let write = Write::Action(action.clone());
            assert_eq!(write.exec(root), action.exec(root));
            assert_eq!(write.parse(&output(0, "", "")), action.parse(&output(0, "", "")));
            assert_eq!(write.parse(&output(127, "", "")), Err("git isn't installed there".into()));
        }
        let argv = |action: &Action| action.terminal_argv().map(|a| a.join(" "));
        assert_eq!(argv(&actions[0]).as_deref(), Some("git fetch"));
        assert_eq!(argv(&actions[1]), None);
        assert_eq!(argv(&actions[2]).as_deref(), Some("git merge --no-edit main"));
        assert_eq!(argv(&actions[3]), None);
        assert_eq!(argv(&Action::Branch(BranchChange::Delete("old".into()))), None);
    }
}
