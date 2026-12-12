use super::*;
use crate::git::diff;
use crate::git::{FileKind, READ_TIMEOUT};
use crate::worktrees::AgainstDefault;
use bytes::Bytes;
use std::path::Path;

fn out(code: u32, stdout: &[u8]) -> ExecOutput {
    ExecOutput {
        code: Some(code),
        signal: None,
        timed_out: false,
        stdout: Bytes::copy_from_slice(stdout),
        stderr: Bytes::new(),
        stdout_cut: false,
        stderr_cut: false,
    }
}

#[test]
fn a_recorded_read_gives_the_staged_the_unstaged_and_the_new_files() {
    let mut stdout = b"n0nce\0/r\0# branch.oid 3f2a\0# branch.head feature\0".to_vec();
    stdout.extend_from_slice(b"1 .M N... 100644 100644 100644 a b notes.txt\0");
    stdout.extend_from_slice(b"2 R. N... 100644 100644 100644 a b R100 renamed.txt\0old.txt\0");
    stdout.extend_from_slice(b"? new.txt\0? second new.txt\0");
    stdout.extend_from_slice(b"\0@n0nce-staged\0diff --git a/old.txt b/renamed.txt\nsimilarity index 100%\nrename from old.txt\nrename to renamed.txt\n");
    stdout.extend_from_slice(b"\0@n0nce-unstaged\0diff --git a/notes.txt b/notes.txt\nindex 1..2 100644\n--- a/notes.txt\n+++ b/notes.txt\n@@ -1 +1,2 @@\n one\n+x\n");
    stdout.extend_from_slice(b"\0@n0nce-new\0diff --git a/new.txt b/new.txt\nnew file mode 100644\nindex 0..3\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1 @@\n+new\n");
    let ChangesRead::Repository(c) = parse_changes(&out(0, &stdout), &Compare::Uncommitted).unwrap() else { panic!() };
    assert_eq!(c.status.branch.as_deref(), Some("feature"));
    assert_eq!(c.status.files.len(), 4);
    assert_eq!(c.staged.len(), 1);
    assert_eq!((c.staged[0].path.as_str(), c.staged[0].change), ("renamed.txt", diff::Change::Renamed));
    let paths: Vec<&str> = c.unstaged.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["notes.txt", "new.txt", "second new.txt"], "a new file past those shown, by name");
    assert_eq!(c.unstaged[1].hunks.len(), 1);
    assert!(c.unstaged[2].hunks.is_empty());
    assert!(!c.cut);
}

#[test]
fn a_branch_read_names_its_base_or_has_none() {
    let stdout = b"n\0/r\0# branch.head feature\0\0@n-base\0main\0@n-branch\0diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n";
    let ChangesRead::Repository(c) = parse_changes(&out(0, stdout), &Compare::Branch).unwrap() else { panic!() };
    assert_eq!(c.base.as_deref(), Some("main"));
    assert_eq!(c.branch.len(), 1);
    let none = b"n\0/r\0# branch.head feature\0\0@n-base\0";
    let ChangesRead::Repository(c) = parse_changes(&out(0, none), &Compare::Branch).unwrap() else { panic!() };
    assert_eq!((c.base, c.branch.len()), (None, 0));
}

#[test]
fn not_a_repository_no_git_and_failures_as_the_bar_s_read() {
    let mut no = out(3, b"");
    no.stderr = Bytes::from_static(b"sh: 1: git: not found\n");
    assert_eq!(parse_changes(&no, &Compare::Uncommitted), Ok(ChangesRead::NoGit));
    no.stderr = Bytes::from_static(b"fatal: not a git repository\n");
    assert_eq!(parse_changes(&no, &Compare::Uncommitted), Ok(ChangesRead::NotARepository));
    let mut bad = out(4, b"/r\0");
    bad.stderr = Bytes::from_static(b"warning: x\nfatal: index file corrupt\n");
    assert_eq!(parse_changes(&bad, &Compare::Uncommitted), Err("fatal: index file corrupt".into()));
}

#[test]
fn writes_run_only_what_was_asked_and_say_git_s_reason() {
    let root = Path::new("/home/me/api");
    let commit = Write::Commit("one hunk\n".into()).exec(root).unwrap();
    let script = &commit.argv[2];
    assert!(script.contains("commit -q -F -"));
    for never in ["-a ", "--no-verify", "--amend", "--force", "stash", "--discard-changes", "add -A", "add ."] {
        assert!(!script.contains(never), "{never}");
    }
    assert_eq!(commit.stdin.as_deref(), Some(&b"one hunk\n"[..]));
    assert_eq!(commit.timeout, Some(COMMIT_TIMEOUT));
    assert!(Write::Commit("  \n".into()).exec(root).is_err());

    let stage = Write::StageFile(vec!["a b.txt".into()]).exec(root).unwrap();
    assert!(stage.argv[2].ends_with("g add -- \"$@\""));
    assert_eq!(stage.argv[4..], ["/home/me/api".to_string(), "a b.txt".to_string()]);
    assert!(Write::StageFile(Vec::new()).exec(root).is_err());

    let switch = Write::Switch { branch: "feat/x".into(), create: false }.exec(root).unwrap();
    assert!(switch.argv[2].contains("switch -q \"$2\"") && !switch.argv[2].contains(" -f "));
    assert!(Write::Switch { branch: "-f".into(), create: true }.exec(root).is_err());

    let hunk = Write::Hunk {
        patch: b"p".to_vec(),
        path: "x".into(),
        direction: diff::Direction::Unstage,
        index_id: "1".into(),
        work_id: None,
        raw: false,
    };
    assert_eq!(hunk.exec(root).unwrap().argv.last().map(String::as_str), Some("yes"), "unstaging reverses");
    assert_eq!(hunk.parse(&out(5, b"")), Err("changed since it was read: read again".into()));
    let mut refused = out(1, b"");
    refused.stderr = Bytes::from_static(
        b"error: Your local changes to the following files would be overwritten by checkout:\n\tnotes.txt\nPlease commit\n",
    );
    let w = Write::Switch { branch: "b".into(), create: false };
    assert!(w.parse(&refused).unwrap_err().starts_with("error: Your local changes"));
    assert_eq!(Write::Commit("m".into()).parse(&out(0, b"3f2a9c1\n")), Ok("3f2a9c1".into()));
}

#[test]
fn branches_are_listed_local_first_and_remote_ones_not_checked_out() {
    let stdout = b"/r\n@local\nrefs/heads/feature\0feature\0\x001794190493\0 \nrefs/heads/main\0main\0origin/main\x001794190000\0*\n@remote\nrefs/remotes/origin/HEAD\0origin\0\x000\0 \nrefs/remotes/origin/main\0origin/main\0\x001794190000\0 \nrefs/remotes/origin/fix\0origin/fix\0\x001794100000\0 \n";
    let b = parse_branches(&out(0, stdout)).unwrap().unwrap();
    let names: Vec<&str> = b.local.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["feature", "main"]);
    assert!(b.local[1].current && !b.local[0].current);
    assert_eq!(b.local[1].upstream.as_deref(), Some("origin/main"));
    let remote: Vec<&str> = b.remote.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(remote, ["origin/fix"], "origin/HEAD and the one main tracks aren't listed");
    let tracked: Vec<&str> = b.tracked.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(tracked, ["origin/main"], "the one main tracks is kept to merge from");
    assert_eq!(parse_branches(&out(3, b"")), Ok(None));
}

#[test]
fn a_remote_branch_of_a_local_ones_name_is_that_one_though_it_tracks_nothing() {
    let stdout = b"/r\n@local\nrefs/heads/feature\0feature\0\x001794190493\0*\n@remote\nrefs/remotes/origin/feature\0origin/feature\0\x001794190000\0 \nrefs/remotes/origin/fix\0origin/fix\0\x001794100000\0 \n";
    let b = parse_branches(&out(0, stdout)).unwrap().unwrap();
    assert_eq!(b.local[0].upstream, None);
    let tracked: Vec<&str> = b.tracked.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(tracked, ["origin/feature"]);
    let remote: Vec<&str> = b.remote.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(remote, ["origin/fix"]);
}

#[test]
fn sizes_and_blobs_are_read_bounded() {
    let e = sizes_exec(Path::new("/r"), &Side::Blob("ab".into()), &Side::File("x y.png".into()));
    assert_eq!(e.argv[5..], ["blob:ab".to_string(), "file:x y.png".to_string()]);
    assert_eq!(parse_sizes(&out(0, b"2300000\n-\n")), Ok((Some(2_300_000), None)));
    assert_eq!(blob_exec(Path::new("/r"), "ab").timeout, Some(READ_TIMEOUT));
}

use crate::git::testing::{Repo, run};

/// A repository with one commit (`README`).
fn committed() -> Repo {
    let repo = Repo::new();
    repo.write("README", b"hello\n");
    repo.git(&["add", "README"]);
    repo.git(&["commit", "-q", "-m", "first"]);
    repo
}

/// The changes view's read of `repo`, through real git.
fn read(repo: &Repo) -> Changes {
    let out = run(&changes_exec(repo.path(), &Compare::Uncommitted));
    match parse_changes(&out, &Compare::Uncommitted) {
        Ok(ChangesRead::Repository(c)) => *c,
        other => panic!("{other:?}: {}", String::from_utf8_lossy(&out.stderr)),
    }
}

/// The working tree of `repo` against `with`, through real git.
fn tree(repo: &Repo, with: ComparedWith) -> Result<Changes, String> {
    let compare = Compare::WorkingTree(with);
    let out = run(&changes_exec(repo.path(), &compare));
    match parse_changes(&out, &compare)? {
        ChangesRead::Repository(c) => Ok(*c),
        other => panic!("{other:?}: {}", String::from_utf8_lossy(&out.stderr)),
    }
}

/// The merge base the daemon would say: `commit`, on main.
fn merge_base(commit: String) -> ComparedWith {
    let counts = AgainstDefault { ahead: 1, behind: 0, files_changed: 3, insertions: 3, deletions: 0 };
    ComparedWith::MergeBase { branch: "main".into(), commit, counts }
}

#[test]
fn the_working_tree_against_the_commit_its_daemon_named_lists_committed_uncommitted_and_new_files() {
    let repo = committed();
    repo.git(&["branch", "-M", "main"]);
    let first = repo.says(&["rev-parse", "HEAD"]);
    repo.git(&["switch", "-q", "-c", "feature"]);
    repo.write("added.rs", b"a\n");
    repo.git(&["add", "added.rs"]);
    repo.git(&["commit", "-q", "-m", "added"]);
    // Main moves on, and is deleted: the read finds no base of its
    // own, and starts from the commit it was given.
    repo.git(&["branch", "-D", "main"]);
    repo.write("README", b"hello\nmore\n");
    repo.write("loose.txt", b"new\n");
    let c = tree(&repo, merge_base(first)).unwrap();
    assert_eq!(c.base, None, "no base is worked out here");
    let listed: Vec<(&str, diff::Change)> = c.branch.iter().map(|f| (f.path.as_str(), f.change)).collect();
    let (modified, new) = (diff::Change::Modified, diff::Change::New);
    assert_eq!(listed, [("README", modified), ("added.rs", new), ("loose.txt", new)]);
    assert!(c.branch[2].old_id.as_ref().is_none_or(|id| id.chars().all(|c| c == '0')), "never tracked");
    assert!(c.staged.is_empty() && c.unstaged.is_empty());
    // A commit the repository no longer has (a list from before it
    // went) is git's failure, said, never an empty diff.
    let gone = tree(&repo, merge_base("0123456789abcdef0123456789abcdef01234567".into()));
    assert!(gone.is_err(), "{gone:?}");
}

#[test]
fn the_working_tree_is_compared_with_its_own_commit_or_with_nothing_when_its_daemon_says_so() {
    // Its own commit: only what isn't committed is listed.
    let repo = committed();
    repo.git(&["branch", "-M", "main"]);
    repo.git(&["switch", "-q", "-c", "feature"]);
    repo.write("added.rs", b"a\n");
    repo.git(&["add", "added.rs"]);
    repo.git(&["commit", "-q", "-m", "added"]);
    repo.write("README", b"hello\nmore\n");
    repo.write("loose.txt", b"new\n");
    let c = tree(&repo, ComparedWith::Head).unwrap();
    let listed: Vec<(&str, diff::Change)> = c.branch.iter().map(|f| (f.path.as_str(), f.change)).collect();
    assert_eq!(listed, [("README", diff::Change::Modified), ("loose.txt", diff::Change::New)]);
    // A branch with no commit: every file is new.
    let unborn = Repo::new();
    unborn.write("staged.rs", b"a\n");
    unborn.git(&["add", "staged.rs"]);
    unborn.write("loose.txt", b"b\n");
    let c = tree(&unborn, ComparedWith::Nothing).unwrap();
    let listed: Vec<(&str, diff::Change)> = c.branch.iter().map(|f| (f.path.as_str(), f.change)).collect();
    assert_eq!(listed, [("staged.rs", diff::Change::New), ("loose.txt", diff::Change::New)]);
}

#[test]
fn the_branch_against_main_has_nothing_to_say_without_one_and_a_dangling_origin_head_falls_through_to_main() {
    let repo = committed();
    repo.git(&["branch", "-M", "work"]);
    let branch = |repo: &Repo| {
        let out = run(&changes_exec(repo.path(), &Compare::Branch));
        let Ok(ChangesRead::Repository(c)) = parse_changes(&out, &Compare::Branch) else { panic!() };
        *c
    };
    let c = branch(&repo);
    assert!(c.branch.is_empty() && c.base.is_none());
    // As the daemon's rule (its worktrees' "vs main" counts): a
    // dangling `origin/HEAD` is no default, and main is compared with.
    repo.git(&["branch", "-M", "main"]);
    repo.git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/trunk"]);
    repo.git(&["switch", "-q", "-c", "feature"]);
    repo.write("added.rs", b"a\n");
    repo.git(&["add", "added.rs"]);
    repo.git(&["commit", "-q", "-m", "added"]);
    let c = branch(&repo);
    assert_eq!(c.base.as_deref(), Some("main"));
    assert_eq!(c.branch.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["added.rs"]);
}

/// Run `write` in `repo`; what git said.
fn change(repo: &Repo, write: &Write) -> Result<String, String> {
    write.parse(&run(&write.exec(repo.path()).unwrap()))
}

#[test]
fn staging_and_unstaging_a_file_take_its_name_as_it_is_never_as_a_pattern() {
    let repo = committed();
    for name in ["*", "a.txt", "b.txt", "[ab].txt", ":(top)x", "x"] {
        repo.write(name, name.as_bytes());
    }
    for name in ["*", "[ab].txt", ":(top)x"] {
        assert_eq!(change(&repo, &Write::StageFile(vec![name.into()])), Ok(String::new()), "{name}");
    }
    assert_eq!(repo.staged(), ["*", ":(top)x", "README", "[ab].txt"], "only the files of those names");
    repo.git(&["add", "-A"]);
    for name in ["*", "[ab].txt", ":(top)x"] {
        assert_eq!(change(&repo, &Write::UnstageFile(vec![name.into()])), Ok(String::new()), "{name}");
    }
    assert_eq!(repo.staged(), ["README", "a.txt", "b.txt", "x"]);
}

#[test]
fn a_hunk_of_a_file_that_isnt_utf_8_is_staged_byte_for_byte() {
    let repo = committed();
    // Latin-1: `café`, then `naïve` added.
    repo.write("l1.txt", b"caf\xe9\n");
    repo.git(&["add", "l1.txt"]);
    repo.git(&["commit", "-q", "-m", "latin-1"]);
    repo.write("l1.txt", b"caf\xe9\nna\xefve\n");
    let c = read(&repo);
    let file = c.unstaged.iter().find(|f| f.path == "l1.txt").unwrap();
    assert_eq!(file.hunks[0].lines[1].text, "na\u{fffd}ve", "shown replaced");
    let write = Write::Hunk {
        patch: diff::hunk_patch(file, 0).unwrap(),
        path: file.path.clone(),
        direction: diff::Direction::Stage,
        index_id: file.old_id.clone().unwrap(),
        work_id: file.new_id.clone(),
        raw: false,
    };
    assert_eq!(change(&repo, &write), Ok(String::new()));
    assert_eq!(repo.says(&["rev-parse", ":0:l1.txt"]), repo.says(&["hash-object", "l1.txt"]));
}

#[test]
fn a_nul_in_a_text_diff_or_a_forged_marker_splits_nothing() {
    let repo = committed();
    let start = "a\n".repeat(4100);
    repo.write("big.txt", start.as_bytes());
    repo.write("zz.txt", b"one\n");
    repo.git(&["add", "big.txt", "zz.txt"]);
    repo.git(&["commit", "-q", "-m", "big"]);
    // Past git's first 8000 bytes, so still text; with markers as an
    // older read wrote them, and one with a guessed nonce.
    let mut changed = start.into_bytes();
    changed.extend_from_slice(b"x\0y\n\0@staged\0\n\0@0123-new\0diff --git a/evil b/evil\n");
    repo.write("big.txt", &changed);
    repo.write("zz.txt", b"two\n");
    repo.write("new.txt", b"n\0@unstaged\0\n");
    let c = read(&repo);
    let paths: Vec<&str> = c.unstaged.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["big.txt", "zz.txt", "new.txt"]);
    assert!(c.staged.is_empty());
    let big = &c.unstaged[0];
    assert!(!big.binary);
    let added: Vec<&[u8]> =
        big.hunks[0].lines.iter().filter(|l| l.kind == diff::LineKind::Added).map(diff::Line::bytes).collect();
    assert_eq!(added, [&b"x\0y"[..], b"\0@staged\0", b"\0@0123-new\0diff --git a/evil b/evil"]);
    assert_eq!(c.unstaged[1].counts(), (1, 1));
}

#[test]
fn new_files_with_quotes_backslashes_or_control_characters_in_their_names_show_their_contents() {
    let repo = committed();
    let names = ["q\"uote.txt", "back\\slash.txt", "new\nline.txt", "tab\t.txt", "plain.txt"];
    for name in names {
        repo.write(name, b"inside\n");
    }
    let c = read(&repo);
    for name in names {
        let f = c.unstaged.iter().find(|f| f.path == name).unwrap_or_else(|| panic!("{name:?}: {c:?}"));
        assert_eq!((f.change, f.hunks.len(), f.counts()), (diff::Change::New, 1, (1, 0)), "{name:?}");
    }
    assert_eq!(c.unstaged.len(), names.len());
}

#[test]
fn a_cut_read_marks_the_patch_it_ended_in_and_gives_the_listed_files_facts() {
    let id = "1111111111111111111111111111111111111111";
    let mut stdout = b"n\0/r\0# branch.head main\0".to_vec();
    stdout.extend_from_slice(format!("1 .M N... 100644 100644 100644 {id} {id} a.txt\0").as_bytes());
    stdout.extend_from_slice(format!("1 .M N... 100644 100644 100644 {id} {id} b.txt\0").as_bytes());
    stdout.extend_from_slice(format!("\0@n-work\0a.txt\0b.txt\0ff\0{id}\n{id}\n.\n").as_bytes());
    stdout.extend_from_slice(format!("\0@n-listed\0new.txt\0f\0{id}\n.\n").as_bytes());
    stdout.extend_from_slice(
        b"\0@n-unstaged\0diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-a\n+A\n",
    );
    stdout.extend_from_slice(b"diff --git a/b.txt b/b.txt\n--- a/b.txt\n+++ b/b.txt\n@@ -1,3 +1,3 @@\n-b\n");
    let mut cut = out(0, &stdout);
    cut.stdout_cut = true;
    let ChangesRead::Repository(c) = parse_changes(&cut, &Compare::Uncommitted).unwrap() else { panic!() };
    let whole: Vec<(&str, bool)> = c.unstaged.iter().map(|f| (f.path.as_str(), f.whole)).collect();
    assert_eq!(whole, [("a.txt", true), ("b.txt", false), ("new.txt", false)]);
    assert_eq!(c.work_ids.len(), 3);
    assert_eq!(c.work_ids["new.txt"], WorkTree::File { id: id.into(), executable: false });
    assert_eq!(c.status.files.iter().filter(|f| f.kind == FileKind::New).count(), 1, "listed from its section");
    assert_eq!(c.status.files[0].index.as_ref().map(|e| e.id.as_str()), Some(id));
    // Not cut, the same patches are whole.
    let ChangesRead::Repository(c) = parse_changes(&out(0, &stdout), &Compare::Uncommitted).unwrap() else { panic!() };
    assert!(c.unstaged[1].whole);
}
