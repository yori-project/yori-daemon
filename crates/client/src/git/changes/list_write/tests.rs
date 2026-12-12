use super::*;
use crate::git::changes::Compare;
use crate::git::scratch::{committed, output, read};
use crate::git::testing::{Repo, run};

/// Run `write` in `repo` as the changes view does.
fn listed(repo: &Repo, write: &ListWrite) -> Result<Listed, String> {
    write.parse(&run(&write.exec(repo.path()).unwrap()))
}

/// What `git status --porcelain` says of `repo`, a line per file.
fn status(repo: &Repo) -> Vec<String> {
    let text = repo.says(&["status", "--porcelain", "-uall"]);
    text.lines().map(str::to_string).collect()
}

/// A read that names every path exactly.
fn any_read() -> Changes {
    Changes::default()
}

#[test]
fn five_thousand_long_paths_past_the_argument_bound_are_staged_then_unstaged_in_one_exec_each() {
    let repo = committed();
    let paths: Vec<String> = (0..5000).map(|i| format!("{i:05}-{}", "p".repeat(94))).collect();
    for p in &paths {
        repo.write(p, b"x\n");
    }
    assert_eq!(paths[0].len(), 100);
    let total: usize = paths.iter().map(|p| p.len() + 1).sum();
    assert!(total > yori_proto::MAX_EXEC_ARGS, "past what the arguments take");
    assert!(list_fits(&paths));
    let stage = any_read().stage_list(paths.clone());
    assert!(stage.exec(repo.path()).unwrap().argv.iter().map(String::len).sum::<usize>() < 64 << 10);
    assert_eq!(listed(&repo, &stage), Ok(Listed::default()));
    assert_eq!(repo.staged().len(), 5001, "every one, and README");
    assert_eq!(listed(&repo, &any_read().unstage_list(paths)), Ok(Listed::default()));
    assert_eq!(repo.staged(), ["README"]);
}

#[test]
fn an_empty_list_or_one_past_the_input_bound_is_refused_before_anything_runs() {
    let root = Path::new("/r");
    let read = any_read();
    assert_eq!(read.stage_list(Vec::new()).exec(root), Err("which files?".into()));
    assert_eq!(read.unstage_list(vec![String::new()]).exec(root), Err("which files?".into()));
    assert_eq!(read.stage_list(vec!["a\0b".into()]).exec(root), Err("which files?".into()));
    let many: Vec<String> = (0..11_000).map(|i| format!("{i:05}-{}", "p".repeat(94))).collect();
    assert!(!list_fits(&many));
    assert_eq!(
        read.stage_list(many.clone()).exec(root),
        Err("too many files to stage at once: stage them in a terminal".into())
    );
    assert_eq!(
        read.unstage_list(many).exec(root),
        Err("too many files to unstage at once: unstage them in a terminal".into())
    );
}

#[test]
fn a_listed_file_gone_since_the_read_or_now_a_folder_is_passed_over_and_counted() {
    let repo = committed();
    repo.write("kept.txt", b"k\n");
    repo.write("tracked.txt", b"t\n");
    repo.git(&["add", "tracked.txt"]);
    repo.git(&["commit", "-q", "-m", "t"]);
    std::fs::remove_file(repo.path().join("tracked.txt")).unwrap();
    std::fs::create_dir(repo.path().join("was-a-file")).unwrap();
    repo.write("was-a-file/unseen.txt", b"u\n");
    let paths = vec!["kept.txt".into(), "tracked.txt".into(), "went.txt".into(), "was-a-file".into()];
    assert_eq!(listed(&repo, &any_read().stage_list(paths)), Ok(Listed { gone: 2, unnamed: 0 }));
    let mut seen = status(&repo);
    seen.sort();
    assert_eq!(seen, ["?? was-a-file/unseen.txt", "A  kept.txt", "D  tracked.txt"], "the deletion staged");
}

#[test]
fn a_listed_nested_repository_is_staged_only_while_it_is_still_a_repository_s_top() {
    let repo = committed();
    for name in ["kept", "unmade"] {
        std::fs::create_dir(repo.path().join(name)).unwrap();
        repo.write(&format!("{name}/inner.txt"), b"i\n");
        repo.git(&["-C", name, "init", "-q"]);
        repo.git(&["-C", name, "add", "."]);
        repo.git(&["-C", name, "commit", "-q", "-m", "n"]);
    }
    let changes = read(&repo, Compare::Uncommitted);
    let listed_new: Vec<&str> = changes.status().files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(listed_new, ["kept/", "unmade/"]);
    // After the read, one is a plain folder: staging it would stage files nobody saw listed.
    std::fs::remove_dir_all(repo.path().join("unmade/.git")).unwrap();
    let stage = changes.stage_list(vec!["kept/".into(), "unmade/".into()]);
    assert_eq!(listed(&repo, &stage), Ok(Listed { gone: 1, unnamed: 0 }));
    assert_eq!(repo.staged(), ["README", "kept"], "the nested repository as itself, never unmade/inner.txt");
}

#[test]
fn every_path_is_the_file_it_names_and_a_name_the_read_couldnt_hold_is_counted_apart() {
    let repo = committed();
    let names = ["*", "-n", ":(top)x", "new\nline", "sp ace", "[ab].txt", "real\u{fffd}.txt", "a.txt"];
    for name in names {
        repo.write(name, name.as_bytes());
    }
    let raw = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"caf\xe9.txt");
    std::fs::write(repo.path().join(raw), b"latin-1\n").unwrap();
    let changes = read(&repo, Compare::Uncommitted);
    assert!(changes.names_exactly("real\u{fffd}.txt"), "a UTF-8 name of its own U+FFFD");
    assert!(!changes.names_exactly("caf\u{fffd}.txt"));
    let mut paths: Vec<String> = names[..7].iter().map(|n| n.to_string()).collect();
    paths.push("caf\u{fffd}.txt".into());
    assert_eq!(listed(&repo, &changes.stage_list(paths.clone())), Ok(Listed { gone: 0, unnamed: 1 }));
    let mut want: Vec<&str> = names[..7].to_vec();
    want.push("README");
    want.sort();
    assert_eq!(repo.staged(), want, "never a.txt, which `[ab].txt` would match as a pattern");
    assert_eq!(listed(&repo, &changes.unstage_list(paths)), Ok(Listed { gone: 0, unnamed: 1 }));
    assert_eq!(repo.staged(), ["README"]);
}

#[test]
fn what_a_login_shell_prints_before_the_script_is_never_counted_gone() {
    let repo = committed();
    repo.write("a.txt", b"a\n");
    let stage = any_read().stage_list(vec!["a.txt".into(), "went.txt".into()]);
    let mut exec = stage.exec(repo.path()).unwrap();
    // A login shell whose startup files print, as the daemon's exec runs through one.
    let mut argv = vec!["/bin/sh".into(), "-c".into(), "printf 'Welcome\\n\\n\\n'; exec \"$@\"".into(), "sh".into()];
    argv.append(&mut exec.argv);
    exec.argv = argv;
    assert_eq!(stage.parse(&run(&exec)), Ok(Listed { gone: 1, unnamed: 0 }));
    assert_eq!(repo.staged(), ["README", "a.txt"]);
}

#[test]
fn a_batch_git_refuses_says_git_s_reason() {
    let stage = any_read().stage_list(vec!["a".into()]);
    let refused = output(124, "", "fatal: Unable to create '/r/.git/index.lock': File exists.\n");
    assert_eq!(stage.parse(&refused), Err("fatal: Unable to create '/r/.git/index.lock': File exists.".into()));
    let marked = format!("motd\n\0@{}-gone\0\n\n", stage.nonce);
    assert_eq!(stage.parse(&output(0, &marked, "")), Ok(Listed { gone: 2, unnamed: 0 }));
    assert_eq!(stage.parse(&output(0, "\n\n", "")), Err("the staging said nothing: read again".into()));
}

#[test]
fn a_list_write_says_which_list_it_is_and_the_paths_it_sends() {
    let repo = committed();
    repo.write("a.txt", b"a\n");
    let raw = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"caf\xe9.txt");
    std::fs::write(repo.path().join(raw), b"latin-1\n").unwrap();
    let changes = read(&repo, Compare::Uncommitted);
    let stage = changes.stage_list(vec!["caf\u{fffd}.txt".into(), "a.txt".into()]);
    assert_eq!((stage.list(), stage.paths()), (List::Stage, &["a.txt".to_string()][..]), "never the unnamed one");
    assert_eq!(changes.unstage_list(vec!["a.txt".into()]).list(), List::Unstage);
}
