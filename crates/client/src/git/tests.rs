use super::*;
use bytes::Bytes;

fn out(code: u32, stdout: &[u8], stderr: &str) -> ExecOutput {
    ExecOutput {
        code: Some(code),
        signal: None,
        timed_out: false,
        stdout: Bytes::copy_from_slice(stdout),
        stderr: Bytes::copy_from_slice(stderr.as_bytes()),
        stdout_cut: false,
        stderr_cut: false,
    }
}

/// Recorded from git 2.43 (`printf`'d records, as the shell line writes
/// them): a branch with an upstream, a modified file, a staged rename
/// with changes, a new file and an unmerged one.
const RECORDED: &[u8] = b"/home/me/api\0\
# branch.oid 3f2a9c1d0e8b7a6f5e4d3c2b1a09f8e7d6c5b4a3\0\
# branch.head feat/auth-refresh\0\
# branch.upstream origin/feat/auth-refresh\0\
# branch.ab +2 -1\0\
1 .M N... 100644 100644 100644 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 src/session/store.rs\0\
2 RM N... 100644 100644 100644 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 R100 docs/a b.md\0docs/old.md\0\
u UU N... 100644 100644 100644 100644 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 Cargo.lock\0\
? new file.txt\0\
@numstat\0\
40\t10\tsrc/session/store.rs\0\
8\t2\t\0docs/old.md\0docs/a b.md\0\
-\t-\tlogo.png\0";

#[test]
fn a_recorded_read_gives_the_branch_ahead_behind_and_counts_of_tracked_files() {
    let GitRead::Repository(s) = parse_read(&out(0, RECORDED, "")).unwrap() else { panic!() };
    assert_eq!(s.root, PathBuf::from("/home/me/api"));
    assert_eq!(s.branch.as_deref(), Some("feat/auth-refresh"));
    assert_eq!(s.head.as_deref(), Some("3f2a9c1d0e8b7a6f5e4d3c2b1a09f8e7d6c5b4a3"));
    assert_eq!(s.upstream.as_deref(), Some("origin/feat/auth-refresh"));
    assert_eq!((s.ahead, s.behind), (2, 1));
    // The binary file counts nothing; the new one isn't tracked.
    assert_eq!((s.added, s.removed), (48, 12));
    assert_eq!(s.files.len(), 4);
    assert_eq!(s.files[0].path, "src/session/store.rs");
    assert_eq!((s.files[0].staged, s.files[0].unstaged, s.files[0].kind), ('.', 'M', FileKind::Changed));
    assert_eq!(s.files[1].path, "docs/a b.md", "a path with a space, whole");
    assert_eq!(s.files[1].from.as_deref(), Some("docs/old.md"));
    assert_eq!(s.files[1].kind, FileKind::Renamed);
    assert_eq!((s.files[2].path.as_str(), s.files[2].kind), ("Cargo.lock", FileKind::Unmerged));
    assert_eq!((s.files[3].path.as_str(), s.files[3].kind), ("new file.txt", FileKind::New));
    assert_eq!(s.counts.len(), 3);
    assert_eq!(s.counts[1].path, "docs/a b.md");
    assert_eq!(s.counts[1].from.as_deref(), Some("docs/old.md"));
    assert_eq!((s.counts[2].added, s.counts[2].removed), (None, None));
    assert!(!s.cut);
}

#[test]
fn a_new_repository_and_a_detached_head_have_no_commit_or_no_branch() {
    let fresh = b"/r\0# branch.oid (initial)\0# branch.head main\0? a\0@numstat\0";
    let GitRead::Repository(s) = parse_read(&out(0, fresh, "")).unwrap() else { panic!() };
    assert_eq!((s.head, s.branch.as_deref(), s.upstream), (None, Some("main"), None));
    assert_eq!((s.added, s.removed, s.ahead, s.behind), (0, 0, 0, 0));
    let detached = b"/r\0# branch.oid 3f2a9c1\0# branch.head (detached)\0@numstat\0";
    let GitRead::Repository(s) = parse_read(&out(0, detached, "")).unwrap() else { panic!() };
    assert_eq!((s.head.as_deref(), s.branch), (Some("3f2a9c1"), None));
}

#[test]
fn not_a_repository_and_no_git_say_nothing_and_another_failure_keeps_why() {
    let not = out(3, b"", "fatal: not a git repository (or any of the parent directories): .git\n");
    assert_eq!(parse_read(&not), Ok(GitRead::NotARepository));
    let gone = out(3, b"", "fatal: cannot change to '/gone': No such file or directory\n");
    assert_eq!(parse_read(&gone), Ok(GitRead::NotARepository));
    assert_eq!(parse_read(&out(3, b"", "sh: 2: git: not found\n")), Ok(GitRead::NoGit));
    assert_eq!(parse_read(&out(127, b"", "")), Ok(GitRead::NoGit));
    let failed = out(4, b"/r\0", "\nfatal: index file corrupt\n");
    assert_eq!(parse_read(&failed), Err("fatal: index file corrupt".to_string()));
    let mut slow = out(0, b"", "");
    (slow.code, slow.timed_out) = (None, true);
    assert!(parse_read(&slow).unwrap_err().contains("10 s"));
    assert!(has_git(&out(0, b"", "")) && !has_git(&out(1, b"", "")));
}

#[test]
fn a_cut_read_says_so_and_keeps_what_came() {
    let GitRead::Repository(s) = parse_read(&ExecOutput { stdout_cut: true, ..out(0, RECORDED, "") }).unwrap() else {
        panic!()
    };
    assert!(s.cut);
    assert_eq!(s.added, 48);
    let half = &RECORDED[..RECORDED.len() / 2];
    let GitRead::Repository(s) = parse_read(&out(0, half, "")).unwrap() else { panic!() };
    assert_eq!(s.branch.as_deref(), Some("feat/auth-refresh"));
    assert!(s.counts.is_empty());
}

#[test]
fn the_read_runs_git_without_locks_in_the_folder_in_the_c_locale_within_10_s() {
    let e = read_exec(Path::new("/home/me/my api"));
    assert_eq!(e.argv[..2], ["/bin/sh".to_string(), "-c".to_string()]);
    assert_eq!(e.argv.last().map(String::as_str), Some("/home/me/my api"), "the folder as one argument");
    assert!(e.argv[2].matches("--no-optional-locks -C \"$d\"").count() == 3);
    assert!(e.argv[2].contains("status --porcelain=v2 --branch -z"));
    assert!(e.argv[2].contains("diff --numstat -z HEAD --"));
    assert!(e.env.contains(&("LC_ALL".into(), "C".into())));
    assert_eq!(e.timeout, Some(Duration::from_secs(10)));
    assert!(e.stdin.is_none());
}

#[test]
fn a_file_named_head_is_counted_like_any_other() {
    let repo = testing::Repo::new();
    repo.write("HEAD", b"one\n");
    repo.write("other.txt", b"a\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", "first"]);
    repo.write("HEAD", b"one\ntwo\n");
    repo.write("other.txt", b"b\n");
    let GitRead::Repository(s) = parse_read(&testing::run(&read_exec(repo.path()))).unwrap() else { panic!() };
    let counts: Vec<(&str, Option<u64>, Option<u64>)> =
        s.counts.iter().map(|c| (c.path.as_str(), c.added, c.removed)).collect();
    assert_eq!(counts, [("HEAD", Some(1), Some(0)), ("other.txt", Some(1), Some(1))]);
    assert_eq!((s.added, s.removed), (2, 1));
}
