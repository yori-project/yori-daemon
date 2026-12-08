//! Commit ▸ in the git menu: amending the last commit and
//! undoing it. Neither is run on a commit the upstream already has, since
//! pushing what it made would need a force push, which nothing here does.

use super::changes::{COMMIT_TIMEOUT, MAX_INPUT, PRELUDE, sh};
use super::outcome::{failure, timed_out};
use crate::git::READ_TIMEOUT;
use crate::{Exec, ExecOutput};
use bytes::Bytes;
use std::path::Path;
use std::time::Duration;

/// The exit code for a last commit that is on the upstream: its short id
/// and the upstream are the output.
const ON_UPSTREAM: u32 = 8;
/// The exit code for no commit to go back to: `HEAD`'s short id (nothing
/// before the first commit) is the output.
const NO_COMMIT_BEFORE: u32 = 9;
/// The exit code for an undo of a merge commit, with its short id.
const MERGE: u32 = 10;

/// The shell test that `HEAD`'s commit is on the branch's upstream,
/// leaving the upstream's name in `$u`. False with no upstream, one that
/// is set but gone, or no commit. The git menu's read asks the same thing
/// to dim these rows ([`super::facts`]), so the two can't disagree.
pub(super) const HEAD_ON_UPSTREAM: &str =
    r#"u=$(g rev-parse --abbrev-ref '@{u}' 2>/dev/null) && g merge-base --is-ancestor HEAD "$u" 2>/dev/null"#;

/// A change to the last commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LastCommit {
    /// `git commit --amend`: what is staged joins the last commit, with
    /// this message, or the last commit's own for `None` or only spaces.
    /// Its hooks run as git runs them.
    Amend(Option<String>),
    /// `git reset --soft HEAD~1`: the last commit is taken back, its
    /// changes left staged.
    Undo,
}

/// Why the last commit can't be changed once it is on the upstream:
/// `3f2a9c1 is on origin/feat: changing it would need a force push`.
pub fn on_upstream(short_id: &str, upstream: &str) -> String {
    format!("{short_id} is on {upstream}: changing it would need a force push")
}

/// Why a merge commit isn't undone from the git menu: "3f2a9c1 is a merge
/// commit: it can't be undone here".
pub fn merge_commit(short_id: &str) -> String {
    format!("{short_id} is a merge commit: it can't be undone here")
}

/// Why there is nothing to undo: `3f2a9c1 is the first commit: there's no
/// commit before it to go back to`.
pub fn first_commit(short_id: &str) -> String {
    format!("{short_id} is the first commit: there's no commit before it to go back to")
}

impl LastCommit {
    /// Its exec in the repository at `root`, or why it can't be run.
    pub fn exec(&self, root: &Path) -> Result<Exec, String> {
        let refuse = format!(
            "if {HEAD_ON_UPSTREAM}; then printf '%s %s' \"$(g rev-parse --short HEAD)\" \"$u\"; exit {ON_UPSTREAM}; fi\n"
        );
        let (change, stdin) = match self {
            LastCommit::Amend(message) => match message.as_deref().filter(|m| !m.trim().is_empty()) {
                Some(message) => ("g commit -q --amend -F - || exit $?\n".to_string(), Some(whole_lines(message)?)),
                None => ("g commit -q --amend --no-edit </dev/null || exit $?\n".to_string(), None),
            },
            LastCommit::Undo => (undo(), None),
        };
        let then = match self {
            LastCommit::Amend(_) => "g rev-parse --short HEAD",
            LastCommit::Undo => "printf '%s' \"$message\"",
        };
        let script = format!("{PRELUDE}{refuse}{change}{then}");
        Ok(sh(script, vec![root.display().to_string()], stdin, self.timeout()))
    }

    /// How its exec ended: the amended commit's short id, or the undone
    /// commit's message for the message field, or why it didn't happen.
    pub fn parse(&self, out: &ExecOutput) -> Result<String, String> {
        if out.timed_out {
            return Err(timed_out(self.timeout()));
        }
        let said = String::from_utf8_lossy(&out.stdout);
        match (out.code, self) {
            (Some(0), LastCommit::Amend(_)) => Ok(said.trim().to_string()),
            (Some(0), LastCommit::Undo) => Ok(said.trim_end().to_string()),
            (Some(ON_UPSTREAM), _) => {
                let (short_id, upstream) = said.trim().split_once(' ').unwrap_or((said.trim(), "the upstream"));
                Err(on_upstream(short_id, upstream))
            }
            (Some(NO_COMMIT_BEFORE), LastCommit::Undo) if said.trim().is_empty() => {
                Err("there's no commit to undo".into())
            }
            (Some(NO_COMMIT_BEFORE), LastCommit::Undo) => Err(first_commit(said.trim())),
            (Some(MERGE), LastCommit::Undo) => Err(merge_commit(said.trim())),
            _ => Err(failure(out)),
        }
    }

    /// How long it may take: an amend runs the commit's hooks.
    fn timeout(&self) -> Duration {
        match self {
            LastCommit::Amend(_) => COMMIT_TIMEOUT,
            LastCommit::Undo => READ_TIMEOUT,
        }
    }
}

/// The shell lines of an undo: the last commit's whole message kept in
/// `$message`, then `HEAD` moved back one commit, the index untouched.
/// A merge commit is refused: going back to its first parent would leave
/// everything the merge brought staged as one change.
fn undo() -> String {
    format!(
        r#"g rev-parse -q --verify 'HEAD~1^{{commit}}' >/dev/null 2>&1 || {{ printf '%s' "$(g rev-parse --short HEAD 2>/dev/null)"; exit {NO_COMMIT_BEFORE}; }}
g rev-parse -q --verify 'HEAD^2^{{commit}}' >/dev/null 2>&1 && {{ printf '%s' "$(g rev-parse --short HEAD)"; exit {MERGE}; }}
message=$(g log -1 --format=%B) || exit $?
g reset -q --soft 'HEAD~1' || exit $?
"#
    )
}

/// A commit message as git reads it from its input: ended by a newline,
/// and no bigger than an exec's input may be.
fn whole_lines(message: &str) -> Result<Bytes, String> {
    let mut text = message.to_string();
    if !text.ends_with('\n') {
        text.push('\n');
    }
    if text.len() > MAX_INPUT {
        return Err("that message is too long".into());
    }
    Ok(Bytes::from(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::action::Action;
    use crate::git::remote::Remote;
    use crate::git::scratch::{Bare, act, committed, ended, output};
    use crate::git::testing::Repo;

    fn last(repo: &Repo, change: LastCommit) -> Result<String, String> {
        act(repo, &Action::LastCommit(change))
    }

    /// A repository with a second commit, "second" and a body, changing `README`.
    fn two_commits() -> Repo {
        let repo = committed();
        repo.write("README", b"hello\nmore\n");
        repo.git(&["commit", "-q", "-a", "-m", "second", "-m", "its body\nin two lines"]);
        repo
    }

    #[test]
    fn last_commit_execs_refuse_a_pushed_commit_first_and_never_skip_hooks_or_reset_hard() {
        let root = Path::new("/home/me/api");
        let amend = LastCommit::Amend(Some("better words".into())).exec(root).unwrap();
        let guard = format!("{PRELUDE}if {HEAD_ON_UPSTREAM}; then ");
        assert!(amend.argv[2].starts_with(&guard) && amend.argv[2].contains("exit 8; fi\ng commit -q --amend -F - ||"));
        assert!(amend.argv[2].ends_with("\ng rev-parse --short HEAD"));
        assert_eq!(amend.stdin.as_deref(), Some(&b"better words\n"[..]), "a newline ends it");
        assert_eq!(amend.timeout, Some(COMMIT_TIMEOUT));
        assert_eq!(amend.argv[4..], ["/home/me/api".to_string()]);

        for keep in [None, Some("  \n".to_string())] {
            let keep = LastCommit::Amend(keep).exec(root).unwrap();
            assert!(keep.argv[2].contains("g commit -q --amend --no-edit </dev/null"));
            assert_eq!(keep.stdin, None);
        }
        let undo = LastCommit::Undo.exec(root).unwrap();
        assert!(undo.argv[2].starts_with(&guard) && undo.argv[2].contains("g reset -q --soft 'HEAD~1'"));
        assert_eq!((undo.timeout, undo.stdin.clone()), (Some(READ_TIMEOUT), None));
        assert!(undo.argv[2].contains("exit 10; }\nmessage=$(g log -1 --format=%B)"));
        for script in [&amend.argv[2], &undo.argv[2]] {
            for never in ["--no-verify", "--force", "--hard", "--mixed", "-a ", "rebase", "push", "stash"] {
                assert!(!script[PRELUDE.len()..].contains(never), "{never}");
            }
        }
        let long = "x".repeat(MAX_INPUT);
        assert_eq!(LastCommit::Amend(Some(long)).exec(root), Err("that message is too long".into()));
    }

    #[test]
    fn last_commit_parse_gives_the_short_id_or_the_message_or_why_not() {
        let amend = LastCommit::Amend(None);
        assert_eq!(amend.parse(&output(0, "3f2a9c1\n", "")), Ok("3f2a9c1".into()));
        assert_eq!(LastCommit::Undo.parse(&output(0, "second\n\nits body\n\n", "")), Ok("second\n\nits body".into()));
        let pushed = "3f2a9c1 is on origin/feat: changing it would need a force push";
        assert_eq!(on_upstream("3f2a9c1", "origin/feat"), pushed);
        for change in [amend.clone(), LastCommit::Undo] {
            assert_eq!(change.parse(&output(8, "3f2a9c1 origin/feat", "")), Err(pushed.into()));
            assert_eq!(change.parse(&output(127, "", "")), Err("git isn't installed there".into()));
            assert_eq!(change.parse(&output(3, "", "")), Err("that folder isn't in a repository any more".into()));
        }
        let first = "3f2a9c1 is the first commit: there's no commit before it to go back to";
        assert_eq!(first_commit("3f2a9c1"), first);
        assert_eq!(LastCommit::Undo.parse(&output(9, "3f2a9c1", "")), Err(first.into()));
        assert_eq!(LastCommit::Undo.parse(&output(9, "", "")), Err("there's no commit to undo".into()));
        assert_eq!(amend.parse(&ended()), Err("git took longer than 60 s, and was ended".into()));
        assert_eq!(LastCommit::Undo.parse(&ended()), Err("git took longer than 10 s, and was ended".into()));
        let hook = output(1, "", "error: hook declined\n");
        assert_eq!(amend.parse(&hook), Err("error: hook declined".into()));
    }

    #[test]
    fn last_commit_amend_takes_what_is_staged_with_a_new_message_or_the_old_one() {
        let repo = two_commits();
        repo.write("added.txt", b"x\n");
        repo.git(&["add", "added.txt"]);
        let short = last(&repo, LastCommit::Amend(Some("second, said better".into()))).unwrap();
        assert_eq!(short, repo.says(&["rev-parse", "--short", "HEAD"]));
        assert_eq!(repo.says(&["log", "-1", "--format=%B"]), "second, said better");
        assert_eq!(repo.says(&["show", "--name-only", "--format="]), "README\nadded.txt");
        assert_eq!(repo.says(&["rev-list", "--count", "HEAD"]), "2", "no new commit");

        repo.write("README", b"hello\nmore\nand more\n");
        repo.git(&["add", "README"]);
        let kept = last(&repo, LastCommit::Amend(None)).unwrap();
        assert_ne!(kept, short);
        assert_eq!(repo.says(&["log", "-1", "--format=%B"]), "second, said better");
        assert_eq!(repo.says(&["status", "--porcelain"]), "");
    }

    #[test]
    fn last_commit_amend_runs_the_repository_s_hooks() {
        let repo = two_commits();
        let hook = repo.path().join(".git/hooks/pre-commit");
        std::fs::write(&hook, "#!/bin/sh\necho 'error: hook declined' >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let head = repo.says(&["rev-parse", "HEAD"]);
        assert_eq!(last(&repo, LastCommit::Amend(Some("new".into()))), Err("error: hook declined".into()));
        assert_eq!(repo.says(&["rev-parse", "HEAD"]), head);
    }

    #[test]
    fn last_commit_undo_gives_the_message_back_and_leaves_its_changes_staged() {
        let repo = two_commits();
        repo.write("loose.txt", b"x\n");
        assert_eq!(last(&repo, LastCommit::Undo), Ok("second\n\nits body\nin two lines".into()));
        assert_eq!(repo.says(&["log", "-1", "--format=%s"]), "first");
        assert_eq!(repo.says(&["status", "--porcelain"]), "M  README\n?? loose.txt");

        let short = repo.says(&["rev-parse", "--short", "HEAD"]);
        assert_eq!(last(&repo, LastCommit::Undo), Err(first_commit(&short)));
        assert_eq!(repo.says(&["status", "--porcelain"]), "M  README\n?? loose.txt", "nothing changed");
        assert_eq!(last(&Repo::new(), LastCommit::Undo), Err("there's no commit to undo".into()));
    }

    #[test]
    fn a_merge_commit_is_not_undone() {
        let repo = two_commits();
        repo.git(&["switch", "-q", "-c", "side", "HEAD~1"]);
        repo.write("side.txt", b"on side\n");
        repo.git(&["add", "side.txt"]);
        repo.git(&["commit", "-q", "-m", "on side"]);
        repo.git(&["switch", "-q", "main"]);
        repo.git(&["merge", "-q", "--no-edit", "side"]);
        let head = repo.says(&["rev-parse", "HEAD"]);
        let short = repo.says(&["rev-parse", "--short", "HEAD"]);
        assert_eq!(last(&repo, LastCommit::Undo), Err(merge_commit(&short)));
        assert_eq!(repo.says(&["rev-parse", "HEAD"]), head, "nothing changed");
        assert_eq!(merge_commit("3f2a9c1"), "3f2a9c1 is a merge commit: it can't be undone here");
    }

    #[test]
    fn last_commit_is_left_alone_once_it_is_on_the_upstream() {
        let repo = two_commits();
        let bare = Bare::new();
        repo.git(&["remote", "add", "origin", &bare.url()]);
        let publish = Remote::Publish { remote: "origin".into(), branch: "main".into() };
        assert_eq!(act(&repo, &Action::Remote(publish)), Ok(String::new()));
        let head = repo.says(&["rev-parse", "HEAD"]);
        let why = on_upstream(&repo.says(&["rev-parse", "--short", "HEAD"]), "origin/main");
        repo.write("README", b"staged\n");
        repo.git(&["add", "README"]);
        for change in [LastCommit::Amend(Some("new".into())), LastCommit::Amend(None), LastCommit::Undo] {
            assert_eq!(last(&repo, change), Err(why.clone()));
        }
        assert_eq!(repo.says(&["rev-parse", "HEAD"]), head);
        assert_eq!(repo.says(&["status", "--porcelain"]), "M  README", "what was staged stays staged");

        repo.git(&["commit", "-q", "-m", "third"]);
        assert_eq!(last(&repo, LastCommit::Undo), Ok("third".into()), "a commit not pushed yet is undone");
    }
}
