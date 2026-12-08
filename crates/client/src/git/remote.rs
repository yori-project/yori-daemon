//! Pull, push, publish and fetch. None ever prompts:
//! with no terminal and these settings, git, its credential helpers and
//! ssh fail and say why instead of asking, and "Run in a terminal" is how
//! a person answers them. Nothing is forced, pruned or rebased.

use super::changes::{PRELUDE, bad_branch_name, reason, sh};
use super::outcome::failure;
use crate::{Exec, ExecOutput};
use std::path::Path;
use std::time::Duration;

/// How long a pull, push, publish or fetch may take.
pub const REMOTE_TIMEOUT: Duration = Duration::from_secs(120);

/// What keeps git and what it starts from asking for a password, a
/// passphrase or a host key.
const NEVER_PROMPT: [(&str, &str); 3] =
    [("GIT_TERMINAL_PROMPT", "0"), ("GCM_INTERACTIVE", "never"), ("SSH_ASKPASS_REQUIRE", "never")];

/// What git prints for a ref it didn't push because the other side has
/// commits this one hasn't.
const REJECTED: &str = "[rejected]";

/// An action that talks to a remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Remote {
    /// `git pull --ff-only`, from the branch's upstream.
    Pull,
    /// `git push`, to the upstream.
    Push,
    /// `git push -u <remote> <branch>`: the branch's first push, which
    /// sets its upstream.
    Publish {
        /// The remote's name.
        remote: String,
        /// The branch, which the remote's is named after.
        branch: String,
    },
    /// `git fetch`: git's default remote, nothing pruned.
    Fetch,
}

impl Remote {
    /// Its exec in the repository at `root`, or why it can't be run.
    pub fn exec(&self, root: &Path) -> Result<Exec, String> {
        let mut args = vec![root.display().to_string()];
        let command = match self {
            Remote::Pull => "g pull --ff-only",
            Remote::Push => "g push",
            Remote::Publish { remote, branch } => {
                if let Some(why) = unpublishable(remote, branch) {
                    return Err(why);
                }
                args.extend([remote.clone(), branch.clone()]);
                "g push -u \"$2\" \"$3\""
            }
            Remote::Fetch => "g fetch",
        };
        let mut exec = sh(format!("{PRELUDE}{command}"), args, None, REMOTE_TIMEOUT);
        exec.env.extend(NEVER_PROMPT.map(|(name, value)| (name.to_string(), value.to_string())));
        Ok(exec)
    }

    /// How its exec ended: nothing to say, or why it didn't happen, in
    /// git's words.
    pub fn parse(&self, out: &ExecOutput) -> Result<String, String> {
        if out.timed_out {
            return Err("git took over 2 minutes".into());
        }
        if out.code == Some(0) {
            return Ok(String::new());
        }
        let pushes = matches!(self, Remote::Push | Remote::Publish { .. });
        if pushes && String::from_utf8_lossy(&out.stderr).contains(REJECTED) {
            return Err(format!("{}: pull first", reason(out, "git refused the push")));
        }
        Err(failure(out))
    }

    /// The same git command for a terminal; `None` for a publish its
    /// exec refuses.
    pub fn terminal_argv(&self) -> Option<Vec<String>> {
        let words: Vec<&str> = match self {
            Remote::Pull => vec!["git", "pull", "--ff-only"],
            Remote::Push => vec!["git", "push"],
            Remote::Publish { remote, branch } => {
                if unpublishable(remote, branch).is_some() {
                    return None;
                }
                vec!["git", "push", "-u", remote, branch]
            }
            Remote::Fetch => vec!["git", "fetch"],
        };
        Some(words.into_iter().map(str::to_string).collect())
    }
}

/// Why `branch` can't be published to `remote`, before git is asked: a
/// name git would read as an option, or as more than a branch (`+name`
/// is a forced push, `a:b` pushes one branch onto another).
fn unpublishable(remote: &str, branch: &str) -> Option<String> {
    if remote.trim().is_empty() {
        return Some("which remote?".into());
    }
    if remote.starts_with('-') || remote.chars().any(|c| c.is_control() || c == ' ') {
        return Some(format!("{remote:?} can't be a remote's name"));
    }
    if let Some(why) = bad_branch_name(branch) {
        return Some(why);
    }
    (branch.starts_with('+') || branch.contains(':'))
        .then(|| format!("{branch:?} can't be published from the git menu"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::action::Action;
    use crate::git::changes::Compare;
    use crate::git::scratch::{Bare, act, committed, ended, output, read, unreachable_url};
    use crate::git::testing::Repo;

    fn publish(remote: &str, branch: &str) -> Remote {
        Remote::Publish { remote: remote.into(), branch: branch.into() }
    }

    fn remote(repo: &Repo, action: Remote) -> Result<String, String> {
        act(repo, &Action::Remote(action))
    }

    /// One more commit in `repo`, changing `name`.
    fn commit(repo: &Repo, name: &str, message: &str) {
        repo.write(name, message.as_bytes());
        repo.git(&["add", name]);
        repo.git(&["commit", "-q", "-m", message]);
    }

    #[test]
    fn remote_execs_run_one_git_command_that_never_prompts_within_two_minutes() {
        let root = Path::new("/home/me/api");
        let cases = [
            (Remote::Pull, "g pull --ff-only", "git pull --ff-only"),
            (Remote::Push, "g push", "git push"),
            (publish("origin", "feat"), "g push -u \"$2\" \"$3\"", "git push -u origin feat"),
            (Remote::Fetch, "g fetch", "git fetch"),
        ];
        for (action, command, terminal) in cases {
            let exec = action.exec(root).unwrap();
            assert_eq!(exec.argv[2], format!("{PRELUDE}{command}"));
            for never in ["--force", "-f ", "--no-verify", "rebase", "--prune", "+"] {
                assert!(!command.contains(never), "{never}");
            }
            for (name, value) in [
                ("GIT_TERMINAL_PROMPT", "0"),
                ("GCM_INTERACTIVE", "never"),
                ("SSH_ASKPASS_REQUIRE", "never"),
                ("LC_ALL", "C"),
            ] {
                assert!(exec.env.contains(&(name.into(), value.into())), "{name}");
            }
            assert_eq!((exec.timeout, exec.stdin.clone()), (Some(Duration::from_secs(120)), None));
            assert_eq!(action.terminal_argv().unwrap().join(" "), terminal);
        }
        let exec = publish("origin", "feat").exec(root).unwrap();
        assert_eq!(exec.argv[4..], ["/home/me/api".to_string(), "origin".into(), "feat".into()]);
    }

    #[test]
    fn remote_publish_refuses_names_git_would_read_as_something_else() {
        let root = Path::new("/r");
        let refused = [
            ("", "feat", "which remote?"),
            ("--mirror", "feat", "\"--mirror\" can't be a remote's name"),
            ("origin", "", "a branch needs a name"),
            ("origin", "--force", "\"--force\" can't be a branch name"),
            ("origin", "+feat", "\"+feat\" can't be published from the git menu"),
            ("origin", "feat:main", "\"feat:main\" can't be published from the git menu"),
        ];
        for (to, branch, why) in refused {
            assert_eq!(publish(to, branch).exec(root), Err(why.into()));
            assert_eq!(publish(to, branch).terminal_argv(), None, "{to} {branch}");
        }
    }

    #[test]
    fn remote_parse_says_nothing_on_success_and_git_s_reason_otherwise() {
        assert_eq!(Remote::Pull.parse(&output(0, "Already up to date.\n", "")), Ok(String::new()));
        for action in [Remote::Pull, Remote::Push, publish("origin", "feat"), Remote::Fetch] {
            assert_eq!(action.parse(&ended()), Err("git took over 2 minutes".into()));
            assert_eq!(action.parse(&output(127, "", "")), Err("git isn't installed there".into()));
            assert_eq!(action.parse(&output(3, "", "")), Err("that folder isn't in a repository any more".into()));
            assert_eq!(action.parse(&output(1, "", "")), Err("git failed".into()));
        }
        let rejected = output(
            1,
            "",
            "To file:///r.git\n ! [rejected]        main -> main (fetch first)\nerror: failed to push some refs to 'file:///r.git'\nhint: Updates were rejected\n",
        );
        let said = "error: failed to push some refs to 'file:///r.git'";
        assert_eq!(Remote::Push.parse(&rejected), Err(format!("{said}: pull first")));
        assert_eq!(publish("origin", "main").parse(&rejected), Err(format!("{said}: pull first")));
        assert_eq!(Remote::Fetch.parse(&rejected), Err(said.into()), "only a push is answered by a pull");
        let diverged = output(
            128,
            "",
            "hint: Diverging branches can't be fast-forwarded\nfatal: Not possible to fast-forward, aborting.\n",
        );
        assert_eq!(Remote::Pull.parse(&diverged), Err("fatal: Not possible to fast-forward, aborting.".into()));
    }

    #[test]
    fn remote_publish_sets_the_upstream_and_push_sends_what_is_ahead() {
        let repo = committed();
        let bare = Bare::new();
        repo.git(&["remote", "add", "origin", &bare.url()]);
        assert!(remote(&repo, Remote::Pull).unwrap_err().contains("no tracking information"), "no upstream yet");
        assert_eq!(remote(&repo, publish("origin", "main")), Ok(String::new()));
        let status = read(&repo, Compare::Uncommitted).status;
        assert_eq!((status.upstream.as_deref(), status.ahead, status.behind), (Some("origin/main"), 0, 0));

        commit(&repo, "a.txt", "second");
        assert_eq!(read(&repo, Compare::Uncommitted).status.ahead, 1);
        assert_eq!(remote(&repo, Remote::Push), Ok(String::new()));
        assert_eq!(read(&repo, Compare::Uncommitted).status.ahead, 0);
        assert_eq!(bare.cloned().says(&["log", "-1", "--format=%s"]), "second");
    }

    #[test]
    fn remote_fetch_shows_what_is_behind_and_pull_brings_it() {
        let bare = Bare::new();
        let repo = bare.published();
        let other = bare.cloned();
        commit(&other, "theirs.txt", "theirs");
        other.git(&["push", "-q"]);

        assert_eq!(read(&repo, Compare::Uncommitted).status.behind, 0, "nothing fetched yet");
        assert_eq!(remote(&repo, Remote::Fetch), Ok(String::new()));
        assert_eq!(read(&repo, Compare::Uncommitted).status.behind, 1);
        assert_eq!(remote(&repo, Remote::Pull), Ok(String::new()));
        assert_eq!(read(&repo, Compare::Uncommitted).status.behind, 0);
        assert_eq!(repo.says(&["rev-parse", "HEAD"]), other.says(&["rev-parse", "HEAD"]));
    }

    #[test]
    fn remote_diverged_pull_changes_nothing_and_a_rejected_push_says_pull_first() {
        let bare = Bare::new();
        let repo = bare.published();
        let other = bare.cloned();
        commit(&other, "theirs.txt", "theirs");
        other.git(&["push", "-q"]);
        commit(&repo, "ours.txt", "ours");
        let head = repo.says(&["rev-parse", "HEAD"]);

        let rejected = remote(&repo, Remote::Push).unwrap_err();
        assert!(rejected.starts_with("error: failed to push") && rejected.ends_with(": pull first"), "{rejected}");
        let diverged = remote(&repo, Remote::Pull).unwrap_err();
        assert!(diverged.starts_with("fatal:") && diverged.contains("fast-forward"), "{diverged}");
        assert_eq!(repo.says(&["rev-parse", "HEAD"]), head);
        assert_eq!(repo.says(&["status", "--porcelain"]), "", "nothing merged, nothing left behind");
        assert_eq!(bare.cloned().says(&["log", "-1", "--format=%s"]), "theirs", "nothing was forced");
    }

    #[test]
    fn remote_that_cant_be_reached_fails_and_says_something() {
        let repo = committed();
        repo.git(&["remote", "add", "origin", &unreachable_url()]);
        repo.git(&["config", "branch.main.remote", "origin"]);
        repo.git(&["config", "branch.main.merge", "refs/heads/main"]);
        for action in [Remote::Fetch, Remote::Pull, Remote::Push, publish("origin", "main")] {
            let why = remote(&repo, action.clone()).unwrap_err();
            assert!(!why.is_empty(), "{action:?}");
        }
    }
}
