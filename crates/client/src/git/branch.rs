//! Branch ▸ in the git menu: renaming the current branch,
//! deleting one that is merged, and merging one into the current. A
//! delete is never forced, and a merge that conflicts is undone at once, so
//! none of these leaves the repository half-way.

use super::changes::{PRELUDE, SWITCH_TIMEOUT, bad_branch_name, sh};
use super::conflicts;
use super::outcome::{failure, timed_out};
use crate::git::READ_TIMEOUT;
use crate::{Exec, ExecOutput};
use std::path::Path;
use std::time::Duration;

/// The exit code for a branch name git doesn't take.
const BAD_NAME: u32 = 6;

/// A change to a repository's branches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchChange {
    /// `git branch -m <name>`: rename the current branch.
    Rename(String),
    /// `git branch -d <branch>`: delete a branch git knows is merged.
    Delete(String),
    /// `git merge --no-edit <branch>`: merge it into the current branch,
    /// a merge commit taking git's message.
    Merge(String),
}

/// What a merge that worked says when the branch had nothing this one
/// lacks: nothing was merged, and the view says so.
pub const ALREADY_UP_TO_DATE: &str = "already up to date";

/// What git prints, exiting 0, for such a merge.
const NOTHING_TO_MERGE: &str = "Already up to date";

impl BranchChange {
    /// Its exec in the repository at `root`, or why it can't be run.
    pub fn exec(&self, root: &Path) -> Result<Exec, String> {
        if let Some(why) = bad_branch_name(self.branch()) {
            return Err(why);
        }
        let script = match self {
            BranchChange::Rename(_) => {
                format!("g check-ref-format --branch \"$2\" >/dev/null 2>&1 || exit {BAD_NAME}\ng branch -m \"$2\"")
            }
            BranchChange::Delete(_) => "g branch -d \"$2\"".into(),
            BranchChange::Merge(_) => conflicts::counting("g merge --no-edit \"$2\"", "g merge --abort >&2 || exit 1"),
        };
        let args = vec![root.display().to_string(), self.branch().to_string()];
        Ok(sh(format!("{PRELUDE}{script}"), args, None, self.timeout()))
    }

    /// How its exec ended: nothing to say, or why it didn't happen, in
    /// git's words but for a name git doesn't take and a merge's conflicts.
    pub fn parse(&self, out: &ExecOutput) -> Result<String, String> {
        if out.timed_out {
            return Err(timed_out(self.timeout()));
        }
        match (out.code, self) {
            (Some(0), BranchChange::Merge(_)) if String::from_utf8_lossy(&out.stdout).contains(NOTHING_TO_MERGE) => {
                Ok(ALREADY_UP_TO_DATE.into())
            }
            (Some(0), _) => Ok(String::new()),
            (Some(BAD_NAME), BranchChange::Rename(name)) => Err(format!("{name:?} can't be a branch name")),
            (Some(conflicts::LEFT), BranchChange::Merge(branch)) => {
                Err(format!("merging {branch} conflicts in {}", conflicts::files(out)))
            }
            _ => Err(failure(out)),
        }
    }

    /// The same git command for a terminal: a merge's only,
    /// and only one its exec would run.
    pub fn terminal_argv(&self) -> Option<Vec<String>> {
        match self {
            BranchChange::Merge(branch) if bad_branch_name(branch).is_none() => {
                Some(["git", "merge", "--no-edit", branch].map(str::to_string).to_vec())
            }
            _ => None,
        }
    }

    /// The branch it names.
    fn branch(&self) -> &str {
        match self {
            BranchChange::Rename(name) | BranchChange::Delete(name) | BranchChange::Merge(name) => name,
        }
    }

    /// How long it may take: a merge writes files as a switch does.
    fn timeout(&self) -> Duration {
        match self {
            BranchChange::Merge(_) => SWITCH_TIMEOUT,
            BranchChange::Rename(_) | BranchChange::Delete(_) => READ_TIMEOUT,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::action::Action;
    use crate::git::scratch::{act, committed, ended, output};
    use crate::git::testing::Repo;

    fn branch(repo: &Repo, change: BranchChange) -> Result<String, String> {
        act(repo, &Action::Branch(change))
    }

    /// One more commit on the branch checked out, writing `name`.
    fn commit(repo: &Repo, name: &str, text: &str) {
        repo.write(name, text.as_bytes());
        repo.git(&["add", name]);
        repo.git(&["commit", "-q", "-m", text.trim()]);
    }

    /// A repository on `main` with a branch `feat` one commit past it.
    fn with_feat() -> Repo {
        let repo = committed();
        repo.git(&["switch", "-q", "-c", "feat"]);
        commit(&repo, "feat.txt", "on feat\n");
        repo.git(&["switch", "-q", "main"]);
        repo
    }

    #[test]
    fn branch_execs_run_one_command_never_forced() {
        let root = Path::new("/home/me/api");
        let cases = [
            (BranchChange::Rename("feat/x".into()), "g branch -m \"$2\"", READ_TIMEOUT),
            (BranchChange::Delete("feat/x".into()), "g branch -d \"$2\"", READ_TIMEOUT),
            (BranchChange::Merge("feat/x".into()), "g merge --no-edit \"$2\"", SWITCH_TIMEOUT),
        ];
        for (change, command, timeout) in cases {
            let exec = change.exec(root).unwrap();
            assert!(exec.argv[2].contains(command), "{command}");
            for never in ["-D", "-M", "--force", " -f", "rebase", "reset", "--no-verify", "stash"] {
                assert!(!exec.argv[2][PRELUDE.len()..].contains(never), "{never} in {command}");
            }
            assert_eq!(exec.argv[4..], ["/home/me/api".to_string(), "feat/x".into()]);
            assert_eq!((exec.timeout, exec.stdin), (Some(timeout), None));
        }
        let rename = BranchChange::Rename("x".into()).exec(root).unwrap();
        assert!(rename.argv[2].contains("g check-ref-format --branch \"$2\" >/dev/null 2>&1 || exit 6\n"));
        let merge = BranchChange::Merge("x".into()).exec(root).unwrap();
        assert!(merge.argv[2].contains("g merge --abort"), "a conflicting merge is undone");
    }

    #[test]
    fn branch_names_git_would_read_as_options_are_refused_before_it_is_asked() {
        let root = Path::new("/r");
        for change in [BranchChange::Rename, BranchChange::Delete, BranchChange::Merge] {
            assert_eq!(change("-D".into()).exec(root), Err("\"-D\" can't be a branch name".into()));
            assert_eq!(change(" ".into()).exec(root), Err("a branch needs a name".into()));
            assert_eq!(change("a b".into()).exec(root), Err("\"a b\" can't be a branch name".into()));
            assert_eq!(change("--abort".into()).terminal_argv(), None);
        }
    }

    #[test]
    fn branch_parse_says_the_bad_name_the_conflicts_or_git_s_reason() {
        let rename = BranchChange::Rename("a..b".into());
        assert_eq!(rename.parse(&output(0, "", "")), Ok(String::new()));
        assert_eq!(rename.parse(&output(6, "", "")), Err("\"a..b\" can't be a branch name".into()));
        assert_eq!(rename.parse(&ended()), Err("git took longer than 10 s, and was ended".into()));
        let merge = BranchChange::Merge("main".into());
        assert_eq!(merge.parse(&output(0, "", "")), Ok(String::new()));
        let nothing_to_merge = merge.parse(&output(0, "Already up to date.\n", ""));
        assert_eq!(nothing_to_merge, Ok(ALREADY_UP_TO_DATE.into()), "said apart from a merge that merged");
        assert_eq!(merge.parse(&output(7, "3", "")), Err("merging main conflicts in 3 files".into()));
        assert_eq!(merge.parse(&output(7, "1", "")), Err("merging main conflicts in 1 file".into()));
        assert_eq!(merge.parse(&ended()), Err("git took longer than 60 s, and was ended".into()));
        assert_eq!(merge.parse(&output(127, "", "")), Err("git isn't installed there".into()));
        let unmerged = output(
            1,
            "",
            "error: the branch 'feat' is not fully merged\nhint: If you are sure you want to delete it, run 'git branch -D feat'\n",
        );
        assert_eq!(
            BranchChange::Delete("feat".into()).parse(&unmerged),
            Err("error: the branch 'feat' is not fully merged".into())
        );
    }

    #[test]
    fn branch_rename_renames_the_current_branch_to_a_name_git_takes() {
        let repo = committed();
        assert_eq!(branch(&repo, BranchChange::Rename("trunk".into())), Ok(String::new()));
        assert_eq!(repo.says(&["branch", "--show-current"]), "trunk");
        assert_eq!(branch(&repo, BranchChange::Rename("a..b".into())), Err("\"a..b\" can't be a branch name".into()));
        repo.git(&["branch", "taken"]);
        let taken = branch(&repo, BranchChange::Rename("taken".into())).unwrap_err();
        assert!(taken.contains("already exists"), "{taken}");
        assert_eq!(repo.says(&["branch", "--show-current"]), "trunk");
    }

    #[test]
    fn branch_delete_takes_a_merged_branch_and_refuses_an_unmerged_one_in_git_s_words() {
        let repo = with_feat();
        repo.git(&["branch", "merged"]);
        assert_eq!(branch(&repo, BranchChange::Delete("merged".into())), Ok(String::new()));
        let refused = branch(&repo, BranchChange::Delete("feat".into())).unwrap_err();
        assert!(refused.starts_with("error:") && refused.contains("not fully merged"), "{refused}");
        assert!(!refused.contains("-D"), "{refused}");
        assert_eq!(repo.says(&["branch", "--format=%(refname:short)"]), "feat\nmain");
    }

    #[test]
    fn branch_merge_fast_forwards_or_makes_a_merge_commit_with_git_s_message() {
        let repo = with_feat();
        assert_eq!(branch(&repo, BranchChange::Merge("feat".into())), Ok(String::new()));
        assert_eq!(repo.says(&["rev-parse", "HEAD"]), repo.says(&["rev-parse", "feat"]), "fast-forward");
        let again = branch(&repo, BranchChange::Merge("feat".into()));
        assert_eq!(again, Ok(ALREADY_UP_TO_DATE.into()), "nothing left to merge is said, not a merge");

        repo.git(&["switch", "-q", "-c", "side", "HEAD~1"]);
        commit(&repo, "side.txt", "on side\n");
        repo.git(&["switch", "-q", "main"]);
        assert_eq!(branch(&repo, BranchChange::Merge("side".into())), Ok(String::new()));
        assert_eq!(repo.says(&["log", "-1", "--format=%s"]), "Merge branch 'side'");
        assert_eq!(repo.says(&["rev-list", "--parents", "-1", "HEAD"]).split(' ').count(), 3, "two parents");
        assert!(branch(&repo, BranchChange::Merge("nowhere".into())).unwrap_err().contains("nowhere"));
    }

    #[test]
    fn branch_merge_that_conflicts_is_undone_and_says_how_many_files() {
        let repo = committed();
        commit(&repo, "other.txt", "base\n");
        repo.git(&["switch", "-q", "-c", "feat"]);
        commit(&repo, "README", "theirs\n");
        repo.write("other.txt", "theirs too\n".as_bytes());
        repo.git(&["commit", "-q", "-a", "-m", "theirs too"]);
        repo.git(&["switch", "-q", "main"]);
        commit(&repo, "README", "ours\n");
        repo.write("other.txt", "ours too\n".as_bytes());
        repo.git(&["commit", "-q", "-a", "-m", "ours too"]);
        let head = repo.says(&["rev-parse", "HEAD"]);

        assert_eq!(branch(&repo, BranchChange::Merge("feat".into())), Err("merging feat conflicts in 2 files".into()));
        assert_eq!(repo.says(&["rev-parse", "HEAD"]), head);
        assert_eq!(repo.says(&["status", "--porcelain"]), "", "no unmerged files, nothing staged");
        assert!(!repo.path().join(".git/MERGE_HEAD").exists(), "no merge left running");
    }
}
