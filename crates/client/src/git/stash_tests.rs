//! The stash actions' tests: each exec's text, each ending's words, and
//! real git in scratch repositories.

use super::*;
use crate::git::action::Action;
use crate::git::changes::{Compare, Write};
use crate::git::diff::LineKind;
use crate::git::scratch::{act, committed, ended, output, read};
use crate::git::testing::{Repo, run};

fn save(message: Option<&str>, new_files: bool) -> Stash {
    Stash::Save { message: message.map(str::to_string), new_files }
}

fn stash(repo: &Repo, action: Stash) -> Result<String, String> {
    act(repo, &Action::Stash(action))
}

fn subjects(repo: &Repo) -> Vec<String> {
    read(repo, Compare::Uncommitted).facts.stashes.into_iter().map(|s| s.subject).collect()
}

/// A repository whose newest stash changes `README`'s line one way, with
/// that line since committed another way: applying it conflicts.
fn conflicting() -> Repo {
    let repo = committed();
    repo.write("README", b"stashed\n");
    repo.git(&["stash", "push", "-q"]);
    repo.write("README", b"committed\n");
    repo.git(&["commit", "-q", "-a", "-m", "second"]);
    repo
}

#[test]
fn stash_execs_run_one_stash_command_by_name() {
    let root = Path::new("/home/me/api");
    let script = |action: &Stash| action.exec(root).unwrap().argv[2].clone();
    assert_eq!(script(&save(None, false)), format!("{PRELUDE}{STASH} push"));
    assert_eq!(script(&save(Some("  "), true)), format!("{PRELUDE}{STASH} push -u"));
    let named = save(Some(" half done "), true).exec(root).unwrap();
    assert_eq!(named.argv[2], format!("{PRELUDE}{STASH} push -u -m \"$2\""));
    assert_eq!(named.argv[4..], ["/home/me/api".to_string(), "half done".into()]);
    assert_eq!((named.timeout, named.stdin), (Some(SWITCH_TIMEOUT), None));

    let cases = [
        (Stash::Apply(0), "apply", "stash@{0}"),
        (Stash::Pop(3), "pop", "stash@{3}"),
        (Stash::Drop(12), "drop", "stash@{12}"),
    ];
    for (action, command, name) in cases {
        let exec = action.exec(root).unwrap();
        assert!(exec.argv[2].contains(&format!("git stash {command} \"$2\"")), "{command}");
        assert_eq!(exec.argv[4..], ["/home/me/api".to_string(), name.into()]);
        for never in ["stash clear", "--force", "reset", "checkout", "merge --abort", "--no-verify", " -D"] {
            assert!(!exec.argv[2].contains(never), "{never}");
        }
    }
    assert_eq!(stash_name(1), "stash@{1}");
    assert_eq!(StashEntry { index: 7, subject: String::new(), age: String::new() }.name(), "stash@{7}");
}

#[test]
fn stash_save_refuses_a_message_of_more_than_one_line_or_too_long() {
    let root = Path::new("/r");
    assert_eq!(save(Some("two\nlines"), false).exec(root), Err("a stash's message is one line".into()));
    assert_eq!(save(Some("a\tb"), false).exec(root), Err("a stash's message is one line".into()));
    // Too big for the exec's arguments: refused here, never at exec.
    let long = "x".repeat(MAX_MESSAGE + 1);
    assert_eq!(save(Some(&long), false).exec(root), Err("a stash's message is at most 64 KiB".into()));
    let fits = save(Some(&long[1..]), false).exec(root).unwrap();
    let size: usize = fits.argv.iter().map(|a| a.len() + 1).sum();
    assert!(size < yori_proto::MAX_EXEC_ARGS / 2, "well within the exec's bound: {size}");
}

#[test]
fn stash_parse_says_nothing_to_stash_the_conflicts_or_git_s_reason() {
    let saved = output(0, "Saved working directory and index state WIP on main: 3f2a9c1 tidy\n", "");
    assert_eq!(save(None, false).parse(&saved), Ok(String::new()));
    let nothing = output(0, "No local changes to save\n", "");
    assert_eq!(save(None, true).parse(&nothing), Err("there's nothing to stash".into()));
    assert_eq!(Stash::Drop(0).parse(&output(0, "Dropped stash@{0}\n", "")), Ok(String::new()));

    assert_eq!(Stash::Apply(0).parse(&output(7, "2", "")), Err("stash@{0} applied with conflicts in 2 files".into()));
    assert_eq!(Stash::Apply(4).parse(&output(7, "1", "")), Err("stash@{4} applied with conflicts in 1 file".into()));
    assert_eq!(
        Stash::Pop(0).parse(&output(7, "2", "")),
        Err("stash@{0} applied with conflicts in 2 files: the stash is kept".into())
    );
    assert_eq!(
        Stash::Pop(1).parse(&output(7, "1", "")),
        Err("stash@{1} applied with conflicts in 1 file: the stash is kept".into())
    );
    let missing = output(1, "", "error: stash@{9} is not a valid reference\n");
    for action in [Stash::Apply(9), Stash::Pop(9), Stash::Drop(9)] {
        assert_eq!(action.parse(&missing), Err("error: stash@{9} is not a valid reference".into()));
        assert_eq!(action.parse(&ended()), Err("git took longer than 60 s, and was ended".into()));
        assert_eq!(action.parse(&output(127, "", "")), Err("git isn't installed there".into()));
        assert_eq!(action.parse(&output(3, "", "")), Err("that folder isn't in a repository any more".into()));
    }
}

#[test]
fn stash_save_takes_tracked_changes_and_new_files_only_when_asked() {
    let repo = committed();
    assert_eq!(stash(&repo, save(None, false)), Err("there's nothing to stash".into()));
    repo.write("new.txt", b"new\n");
    assert_eq!(stash(&repo, save(None, false)), Err("there's nothing to stash".into()), "only a new file");

    repo.write("README", b"changed\n");
    assert_eq!(stash(&repo, save(None, false)), Ok(String::new()));
    assert_eq!(repo.says(&["status", "--porcelain"]), "?? new.txt", "the new file stays");
    let short = repo.says(&["rev-parse", "--short", "HEAD"]);
    assert_eq!(subjects(&repo), [format!("WIP on main: {short} first")]);

    assert_eq!(stash(&repo, save(Some("with the new file"), true)), Ok(String::new()));
    assert_eq!(repo.says(&["status", "--porcelain"]), "");
    assert_eq!(subjects(&repo), ["On main: with the new file".to_string(), format!("WIP on main: {short} first")]);
}

#[test]
fn stash_apply_pop_and_drop_take_the_stash_at_their_index() {
    let repo = committed();
    for (name, message) in [("a.txt", "a"), ("b.txt", "b"), ("c.txt", "c")] {
        repo.write(name, b"x\n");
        assert_eq!(stash(&repo, save(Some(message), true)), Ok(String::new()));
    }
    assert_eq!(subjects(&repo), ["On main: c", "On main: b", "On main: a"]);

    assert_eq!(stash(&repo, Stash::Apply(2)), Ok(String::new()));
    assert_eq!(repo.says(&["status", "--porcelain"]), "?? a.txt");
    assert_eq!(subjects(&repo).len(), 3, "apply keeps it");
    assert_eq!(stash(&repo, Stash::Pop(1)), Ok(String::new()));
    assert_eq!(repo.says(&["status", "--porcelain"]), "?? a.txt\n?? b.txt");
    assert_eq!(subjects(&repo), ["On main: c", "On main: a"]);
    assert_eq!(stash(&repo, Stash::Drop(1)), Ok(String::new()));
    assert_eq!(subjects(&repo), ["On main: c"]);
    assert!(!repo.path().join("c.txt").exists());

    let missing = stash(&repo, Stash::Drop(5)).unwrap_err();
    assert!(missing.contains("stash"), "git says there is no such stash: {missing}");
    assert_eq!(subjects(&repo), ["On main: c"]);
}

#[test]
fn stash_pop_that_conflicts_keeps_the_stash_and_the_read_lists_the_conflict_until_it_is_staged() {
    let repo = conflicting();
    assert_eq!(
        stash(&repo, Stash::Pop(0)),
        Err("stash@{0} applied with conflicts in 1 file: the stash is kept".into())
    );
    let c = read(&repo, Compare::Uncommitted);
    assert_eq!(c.facts.stashes.len(), 1, "kept");
    assert_eq!(c.conflicts.iter().map(|d| d.path.as_str()).collect::<Vec<_>>(), ["README"]);
    let added: Vec<&str> =
        c.conflicts[0].hunks[0].lines.iter().filter(|l| l.kind == LineKind::Added).map(|l| l.text.as_str()).collect();
    assert_eq!(added.first().copied(), Some("<<<<<<< Updated upstream"), "{added:?}");
    assert!(added.contains(&"=======") && added.contains(&"stashed") && added.contains(&">>>>>>> Stashed changes"));
    assert!(c.unstaged.is_empty() && c.staged.is_empty(), "{c:?}");

    let again = stash(&repo, Stash::Apply(0)).unwrap_err();
    assert!(!again.contains("applied with conflicts"), "git refused it for the files already unmerged: {again}");

    repo.write("README", b"resolved\n");
    let stage = Write::StageFile(vec!["README".into()]);
    assert_eq!(stage.parse(&run(&stage.exec(repo.path()).unwrap())), Ok(String::new()));
    let c = read(&repo, Compare::Uncommitted);
    assert!(c.conflicts.is_empty(), "{:?}", c.conflicts);
    assert_eq!(c.staged.iter().map(|d| d.path.as_str()).collect::<Vec<_>>(), ["README"]);
}

#[test]
fn stash_apply_that_conflicts_says_how_many_files_and_leaves_them() {
    let repo = conflicting();
    assert_eq!(stash(&repo, Stash::Apply(0)), Err("stash@{0} applied with conflicts in 1 file".into()));
    assert_eq!(repo.says(&["status", "--porcelain"]), "UU README", "left as git leaves it");
}
