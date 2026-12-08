//! What the git menu must know to dim its rows: the remotes,
//! whether the last commit can be changed or undone, and the stashes.
//! Read with the changes, in the same exec, as its `facts` section.

use super::last_commit::HEAD_ON_UPSTREAM;
use super::stash::{STASHES, StashEntry};

/// What a changes view's read found for the git menu.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Facts {
    /// The repository's remotes, as `git remote` lists them.
    pub remotes: Vec<String>,
    /// `HEAD` has no commit before it (or there is no commit).
    pub first_commit: bool,
    /// `HEAD`'s commit is on the branch's upstream already (changing it
    /// would need a force push).
    pub head_on_upstream: bool,
    /// HEAD's commit is a merge: it has a second parent.
    pub head_is_merge: bool,
    /// The stashes, newest first, at most [`STASHES`].
    pub stashes: Vec<StashEntry>,
}

/// The shell lines of the `facts` section, each fact a line that starts
/// with its letter: `r <remote>`, `f` (first commit), `u` (`HEAD` is on
/// the upstream), `s <age><TAB><subject>` for each stash in git's order,
/// so a stash's place is its index whatever `log.date` makes git call it.
/// A remote's name has no space and no line holds a newline of its own.
pub(super) fn script() -> String {
    format!(
        "g remote 2>/dev/null | sed 's/^/r /'
g rev-parse -q --verify 'HEAD~1^{{commit}}' >/dev/null 2>&1 || echo f
if {HEAD_ON_UPSTREAM}; then echo u; fi
g rev-parse -q --verify 'HEAD^2^{{commit}}' >/dev/null 2>&1 && echo m
g stash list -n {STASHES} --format='s %cr%x09%gs' 2>/dev/null"
    )
}

/// A read's section `name` with `body`: the `facts` one is read into
/// `facts`; any other is none of the read's, and skipped.
pub(super) fn section(name: &[u8], body: &[u8], facts: &mut Facts) {
    if name == b"facts" {
        *facts = parse(body);
    }
}

/// The facts its section holds. A line that is none of them is skipped.
pub(super) fn parse(body: &[u8]) -> Facts {
    let mut facts = Facts::default();
    for line in String::from_utf8_lossy(body).lines() {
        if let Some(remote) = line.strip_prefix("r ") {
            facts.remotes.push(remote.to_string());
        } else if line == "f" {
            facts.first_commit = true;
        } else if line == "u" {
            facts.head_on_upstream = true;
        } else if line == "m" {
            facts.head_is_merge = true;
        } else if let Some((age, subject)) = line.strip_prefix("s ").and_then(|s| s.split_once('\t'))
            && facts.stashes.len() < STASHES
        {
            let index = facts.stashes.len() as u32;
            facts.stashes.push(StashEntry { index, subject: subject.to_string(), age: age.to_string() });
        }
    }
    facts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::action::Action;
    use crate::git::changes::{Compare, changes_exec};
    use crate::git::remote::Remote;
    use crate::git::scratch::{Bare, act, committed, read};
    use crate::git::testing::Repo;
    use std::path::Path;

    #[test]
    fn facts_parse_reads_a_recorded_section() {
        let body = b"r origin\nr upstream\nf\nu\ns 2 hours ago\tWIP on main: 3f2a9c1 tidy\ns 3 days ago\tOn main: a\ttab\nnoise\n";
        let facts = parse(body);
        assert_eq!(facts.remotes, ["origin", "upstream"]);
        assert!(facts.first_commit && facts.head_on_upstream);
        let entry = |index, subject: &str, age: &str| StashEntry { index, subject: subject.into(), age: age.into() };
        assert_eq!(
            facts.stashes,
            [entry(0, "WIP on main: 3f2a9c1 tidy", "2 hours ago"), entry(1, "On main: a\ttab", "3 days ago")]
        );
        assert_eq!(parse(b""), Facts::default());
        let many = "s now\tx\n".repeat(STASHES + 5);
        assert_eq!(parse(many.as_bytes()).stashes.len(), STASHES);
    }

    #[test]
    fn facts_section_is_read_for_both_comparisons_before_anything_that_can_end_the_read() {
        for compare in [Compare::Uncommitted, Compare::Branch] {
            let script = changes_exec(Path::new("/r"), &compare).argv[2].clone();
            let facts = script.find("-facts\\0").unwrap();
            assert!(facts < script.find("if [ \"$2\" = branch ]").unwrap());
            assert!(script.contains(&format!("stash list -n {STASHES} ")) && !script.contains("FACTS"));
        }
    }

    #[test]
    fn facts_say_the_first_commit_the_remotes_and_the_stashes() {
        let empty = Repo::new();
        assert!(read(&empty, Compare::Uncommitted).facts.first_commit, "no commit at all");
        let repo = committed();
        let facts = read(&repo, Compare::Uncommitted).facts;
        assert_eq!(facts, Facts { first_commit: true, ..Facts::default() });

        repo.write("README", b"hello\nmore\n");
        repo.git(&["commit", "-q", "-a", "-m", "second"]);
        repo.git(&["remote", "add", "origin", "file:///nowhere/x.git"]);
        repo.git(&["remote", "add", "backup", "file:///nowhere/y.git"]);
        repo.write("README", b"one\n");
        repo.git(&["stash", "push", "-q"]);
        repo.write("README", b"two\n");
        repo.git(&["-c", "log.date=iso", "stash", "push", "-q", "-m", "named"]);
        for compare in [Compare::Uncommitted, Compare::Branch] {
            let facts = read(&repo, compare).facts;
            assert!(!facts.first_commit && !facts.head_on_upstream);
            assert_eq!(facts.remotes, ["backup", "origin"]);
            let subjects: Vec<(u32, &str)> = facts.stashes.iter().map(|s| (s.index, s.subject.as_str())).collect();
            let short = repo.says(&["rev-parse", "--short", "HEAD"]);
            assert_eq!(subjects, [(0, "On main: named"), (1, format!("WIP on main: {short} second").as_str())]);
            assert!(facts.stashes[0].age.ends_with(" ago"), "{:?}", facts.stashes[0].age);
        }
    }

    #[test]
    fn facts_say_head_is_on_the_upstream_only_while_it_is() {
        let repo = committed();
        let bare = Bare::new();
        repo.git(&["remote", "add", "origin", &bare.url()]);
        assert!(!read(&repo, Compare::Uncommitted).facts.head_on_upstream, "no upstream");
        assert!(!read(&repo, Compare::Uncommitted).facts.head_is_merge, "a plain commit");
        let publish = Remote::Publish { remote: "origin".into(), branch: "main".into() };
        assert_eq!(act(&repo, &Action::Remote(publish)), Ok(String::new()));
        assert!(read(&repo, Compare::Uncommitted).facts.head_on_upstream, "right after publish");
        repo.write("README", b"hello\nmore\n");
        repo.git(&["commit", "-q", "-a", "-m", "second"]);
        assert!(!read(&repo, Compare::Uncommitted).facts.head_on_upstream, "a new local commit");
        repo.git(&["reset", "-q", "--hard", "HEAD~1"]);
        repo.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
        assert!(!read(&repo, Compare::Uncommitted).facts.head_on_upstream, "an upstream that is set but gone");
        // A merge commit has a second parent.
        repo.git(&["switch", "-q", "-c", "side"]);
        repo.write("side.txt", b"s\n");
        repo.git(&["add", "side.txt"]);
        repo.git(&["commit", "-q", "-m", "side"]);
        repo.git(&["switch", "-q", "main"]);
        repo.git(&["merge", "-q", "--no-ff", "--no-edit", "side"]);
        assert!(read(&repo, Compare::Uncommitted).facts.head_is_merge);
    }
}
