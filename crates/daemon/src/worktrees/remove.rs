//! Removing a linked worktree: git's own
//! `worktree remove`, run for the repository as a whole (in its main
//! checkout, or the bare repository), then its branch's `branch -d` when
//! asked. What git refuses stays refused, in its words.
//!
//! A removal runs to its end. It is never ended at a read's time limit,
//! and it goes on if the connection that asked for it goes: a removal
//! stopped halfway would leave a worktree half removed.

use super::git::{GIT, run};
use super::listed::Listed;
use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};
use yori_proto::{BranchOutcome, Head};

/// What a removal was asked to do besides removing.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Asked {
    /// Git's `--force`, once: changes and submodules go; a lock still
    /// refuses.
    pub force: bool,
    /// Delete its branch afterwards, if git finds it merged.
    pub delete_branch: bool,
}

/// Remove `worktree` of the repository git is run for in `root`. An error
/// is git's refusal, with nothing removed, or its failure partway (a file
/// it couldn't delete), in its words.
pub(crate) async fn remove(root: &Path, worktree: &Listed, asked: Asked) -> Result<BranchOutcome> {
    let removal = Removal { program: GIT.into(), root: root.into(), worktree: worktree.clone(), asked };
    removal.finish().await
}

/// One removal, owning what it needs: it outlives whoever asked for it.
struct Removal {
    program: String,
    root: PathBuf,
    worktree: Listed,
    asked: Asked,
}

impl Removal {
    /// Run it on a task of its own and wait for it. The task isn't ended
    /// when the wait is dropped (its connection gone): nobody owns it but
    /// git's own end.
    async fn finish(self) -> Result<BranchOutcome> {
        tokio::spawn(self.run()).await.context("the removal's task ended")?
    }

    async fn run(self) -> Result<BranchOutcome> {
        let mut args = vec!["worktree", "remove"];
        if self.asked.force {
            args.push("--force");
        }
        args.extend(["--", self.worktree.path.as_str()]);
        let removed = run(&self.program, None, &self.root, &args).await?;
        if !removed.ok {
            bail!("{}", removed.words());
        }
        Ok(match &self.worktree.head {
            Head::Branch(branch) if self.asked.delete_branch => self.delete_merged(branch).await,
            _ => BranchOutcome::NotAsked,
        })
    }

    /// `git branch -d`, never `-D`: a branch git doesn't find merged is
    /// kept. The worktree is removed by now, so a git that can't even be
    /// run is a branch kept too, never an error.
    async fn delete_merged(&self, branch: &str) -> BranchOutcome {
        let branch = branch.to_string();
        match run(&self.program, None, &self.root, &["branch", "-d", "--", &branch]).await {
            Ok(deleted) if deleted.ok => BranchOutcome::Deleted { branch },
            Ok(kept) => BranchOutcome::Kept { branch, reason: kept.words() },
            Err(e) => BranchOutcome::Kept { branch, reason: e.to_string() },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktrees::scratch::Scratch;
    use crate::worktrees::until::until;

    fn removal(program: &Path, scratch: &Scratch, delete_branch: bool) -> Removal {
        let worktree = Listed {
            path: scratch.path().join("tree").display().to_string(),
            head: Head::Branch("fix".into()),
            commit: None,
            locked: false,
            gone: false,
        };
        let asked = Asked { force: false, delete_branch };
        Removal { program: program.display().to_string(), root: scratch.path().into(), worktree, asked }
    }

    #[tokio::test]
    async fn a_removal_goes_on_finish_branch_and_all_when_whoever_asked_stops_waiting() {
        let scratch = Scratch::new();
        // Stands in for a git that takes a while to remove: it says when
        // it began, and when the branch is deleted.
        let script = "cd \"$4\" || exit 1\ncase \"$5\" in\n\
                      worktree) echo began > began && sleep 1 ;;\n\
                      branch) echo deleted > deleted ;;\nesac\n";
        let slow = scratch.program("slow-git", script);
        let waiting = tokio::spawn(removal(&slow, &scratch, true).finish());
        until("the removal never began", || scratch.path().join("began").exists()).await;
        // The connection goes: its request is dropped mid-removal.
        waiting.abort();
        assert!(waiting.await.unwrap_err().is_cancelled());
        until("the removal was ended with its request", || scratch.path().join("deleted").exists()).await;
    }

    #[tokio::test]
    async fn a_branch_git_cant_be_run_for_after_the_removal_is_kept_never_an_error() {
        let scratch = Scratch::new();
        // Removes, then is gone itself: the branch's git can't be started.
        let once = scratch.program("once-git", "rm \"$0\"\n");
        let outcome = removal(&once, &scratch, true).run().await.unwrap();
        let BranchOutcome::Kept { branch, reason } = outcome else { panic!("{outcome:?}") };
        assert_eq!(branch, "fix");
        assert!(reason.starts_with("can't run git on this machine: "), "{reason}");
    }
}
