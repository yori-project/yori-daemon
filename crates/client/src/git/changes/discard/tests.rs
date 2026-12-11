use super::*;
use crate::git::changes::{Changes, Compare, WorkTree};
use crate::git::scratch::{committed, read};
use crate::git::testing::{Repo, run};
use std::os::unix::fs::{PermissionsExt, symlink};

/// What a discard of `discard` in `repo` came to.
fn discard(repo: &Repo, discard: &Discard) -> Result<Result<(), NotDiscarded>, String> {
    discard.parse(&run(&discard.exec(repo.path())))
}

/// `repo`'s changes now.
fn now(repo: &Repo) -> Changes {
    read(repo, Compare::Uncommitted)
}

/// The bytes of `name` in `repo`'s work tree.
fn bytes(repo: &Repo, name: &str) -> Vec<u8> {
    std::fs::read(repo.path().join(name)).unwrap()
}

/// `name`'s index blob.
fn index_of(repo: &Repo, name: &str) -> String {
    repo.says(&["rev-parse", &format!(":0:{name}")])
}

/// The changed path `name`'s whole discard, its kind checked.
fn file_discard(changes: &Changes, name: &str, kind: DiscardKind) -> Discard {
    let d = changes.discard_file(name).unwrap_or_else(|why| panic!("{name}: {why:?}"));
    assert_eq!((d.path(), d.kind()), (name, kind));
    d
}

/// A repository with `lines.txt` (twelve lines) committed.
fn with_lines() -> Repo {
    let repo = committed();
    repo.write("lines.txt", b"a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n");
    repo.git(&["add", "lines.txt"]);
    repo.git(&["commit", "-q", "-m", "lines"]);
    repo
}

#[test]
fn a_changed_file_goes_back_to_the_index_and_its_staged_part_stays() {
    let repo = with_lines();
    repo.write("lines.txt", b"A\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n");
    repo.git(&["add", "lines.txt"]);
    repo.write("lines.txt", b"A\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nL\n");
    let staged = index_of(&repo, "lines.txt");
    let d = file_discard(&now(&repo), "lines.txt", DiscardKind::Changes);
    assert_eq!(discard(&repo, &d), Ok(Ok(())));
    assert_eq!(bytes(&repo, "lines.txt"), b"A\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n", "the staged A stays");
    assert_eq!(index_of(&repo, "lines.txt"), staged, "the index isn't written");
    assert!(no_set_aside_copy(&repo));
}

/// No `.yori-discard-` file is left anywhere in `repo`.
fn no_set_aside_copy(repo: &Repo) -> bool {
    !String::from_utf8_lossy(&repo.git(&["ls-files", "-o"])).contains(".yori-discard-")
}

#[test]
fn a_change_of_mode_a_binary_file_a_symlink_and_a_change_of_type_go_back_whole() {
    let repo = committed();
    repo.write("run.sh", b"echo\n");
    repo.write("blob.bin", b"\0\x01\x02");
    repo.write("plain", b"p\n");
    symlink("README", repo.path().join("link")).unwrap();
    repo.git(&["add", "."]);
    repo.git(&["commit", "-q", "-m", "kinds"]);
    std::fs::set_permissions(repo.path().join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    repo.write("blob.bin", b"\0\x09\x09");
    std::fs::remove_file(repo.path().join("link")).unwrap();
    symlink("elsewhere", repo.path().join("link")).unwrap();
    std::fs::remove_file(repo.path().join("plain")).unwrap();
    symlink("README", repo.path().join("plain")).unwrap();
    let changes = now(&repo);
    for name in ["run.sh", "blob.bin", "link", "plain"] {
        assert_eq!(discard(&repo, &file_discard(&changes, name, DiscardKind::Changes)), Ok(Ok(())), "{name}");
    }
    let mode = std::fs::metadata(repo.path().join("run.sh")).unwrap().permissions().mode();
    assert_eq!(mode & 0o111, 0, "not executable again");
    assert_eq!(bytes(&repo, "blob.bin"), b"\0\x01\x02");
    assert_eq!(std::fs::read_link(repo.path().join("link")).unwrap(), Path::new("README"));
    assert!(!repo.path().join("plain").is_symlink());
    assert_eq!(bytes(&repo, "plain"), b"p\n");
    assert_eq!(repo.says(&["status", "--porcelain"]), "");
}

#[test]
fn a_new_file_is_deleted_with_the_folders_it_leaves_empty_and_a_deleted_one_restored() {
    let repo = committed();
    std::fs::create_dir_all(repo.path().join("a/b")).unwrap();
    std::fs::create_dir_all(repo.path().join("a/keep")).unwrap();
    repo.write("a/keep/other.txt", b"o\n");
    repo.write("a/b/new.txt", b"n\n");
    std::fs::remove_file(repo.path().join("README")).unwrap();
    let changes = now(&repo);
    assert_eq!(discard(&repo, &file_discard(&changes, "a/b/new.txt", DiscardKind::Delete)), Ok(Ok(())));
    assert!(!repo.path().join("a/b").exists(), "the folder it left empty");
    assert!(repo.path().join("a/keep/other.txt").exists(), "never a folder with something in it");
    assert_eq!(discard(&repo, &file_discard(&changes, "README", DiscardKind::Restore)), Ok(Ok(())));
    assert_eq!(bytes(&repo, "README"), b"hello\n");
    // The top folder is never removed, even when it would be empty.
    let lone = Repo::new();
    lone.write("only.txt", b"x\n");
    assert_eq!(discard(&lone, &file_discard(&now(&lone), "only.txt", DiscardKind::Delete)), Ok(Ok(())));
    assert!(lone.path().join(".git").exists());
}

#[test]
fn a_hunk_is_taken_back_out_of_the_work_tree_alone() {
    let repo = with_lines();
    repo.write("lines.txt", b"A\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nL\n");
    let index = index_of(&repo, "lines.txt");
    let changes = now(&repo);
    assert_eq!(changes.unstaged[0].hunks.len(), 2);
    let d = changes.discard_hunk("lines.txt", 1).unwrap();
    assert_eq!(d.kind(), DiscardKind::Hunk);
    assert_eq!(discard(&repo, &d), Ok(Ok(())));
    assert_eq!(bytes(&repo, "lines.txt"), b"A\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n");
    assert_eq!(index_of(&repo, "lines.txt"), index);
    assert!(no_set_aside_copy(&repo));
}

#[test]
fn a_file_changed_since_the_read_is_refused_and_left_as_it_is_for_every_kind() {
    let repo = with_lines();
    repo.write("lines.txt", b"A\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nL\n");
    repo.write("new.txt", b"n\n");
    std::fs::remove_file(repo.path().join("README")).unwrap();
    let changes = now(&repo);
    let edits: [(&str, &[u8]); 2] = [("lines.txt", b"agent's edit\n"), ("new.txt", b"agent's new\n")];
    for (name, edit) in edits {
        repo.write(name, edit);
        let changed = Err(NotDiscarded::Changed);
        assert_eq!(discard(&repo, &changes.discard_file(name).unwrap()), Ok(changed), "{name}");
        assert_eq!(bytes(&repo, name), edit);
    }
    let changed = Err(NotDiscarded::Changed);
    assert_eq!(discard(&repo, &changes.discard_hunk("lines.txt", 0).unwrap()), Ok(changed));
    // A file appears where one was deleted: Restore file leaves it.
    repo.write("README", b"someone's\n");
    let changed = Err(NotDiscarded::Changed);
    assert_eq!(discard(&repo, &changes.discard_file("README").unwrap()), Ok(changed));
    assert_eq!(bytes(&repo, "README"), b"someone's\n");
    assert!(no_set_aside_copy(&repo));
}

#[test]
fn an_index_changed_since_the_read_or_an_exec_bit_is_refused() {
    let repo = with_lines();
    repo.write("lines.txt", b"A\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n");
    let changes = now(&repo);
    repo.git(&["add", "lines.txt"]);
    repo.write("lines.txt", b"A\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n");
    let changed = Err(NotDiscarded::Changed);
    assert_eq!(discard(&repo, &changes.discard_file("lines.txt").unwrap()), Ok(changed.clone()));
    repo.git(&["reset", "-q", "--", "lines.txt"]);
    // The index's mode alone, its blob the same.
    let changes = now(&repo);
    let blob = index_of(&repo, "lines.txt");
    repo.git(&["update-index", "--cacheinfo", &format!("100755,{blob},lines.txt")]);
    assert_eq!(discard(&repo, &changes.discard_file("lines.txt").unwrap()), Ok(changed.clone()));
    repo.git(&["update-index", "--cacheinfo", &format!("100644,{blob},lines.txt")]);
    let changes = now(&repo);
    std::fs::set_permissions(repo.path().join("lines.txt"), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(discard(&repo, &changes.discard_file("lines.txt").unwrap()), Ok(changed));
    assert_eq!(bytes(&repo, "lines.txt"), b"A\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n");
}

#[test]
fn a_hunk_of_a_filtered_file_with_its_own_line_endings_leaves_the_others_byte_for_byte() {
    let repo = committed();
    repo.git(&["config", "core.autocrlf", "true"]);
    repo.git(&["config", "filter.upper.clean", "tr a-z A-Z"]);
    repo.git(&["config", "filter.upper.smudge", "tr A-Z a-z"]);
    repo.write(".gitattributes", b"*.up filter=upper\n");
    let original: String = (1..=30).map(|i| format!("line {i}\r\n")).collect();
    for name in ["crlf.txt", "filtered.up"] {
        repo.write(name, original.as_bytes());
    }
    repo.git(&["add", "."]);
    repo.git(&["commit", "-q", "-m", "filtered"]);
    let edited = original.replace("line 2\r\n", "line two\r\n").replace("line 28\r\n", "line twenty-eight\r\n");
    for name in ["crlf.txt", "filtered.up"] {
        repo.write(name, edited.as_bytes());
    }
    let changes = now(&repo);
    let want = original.replace("line 2\r\n", "line two\r\n");
    for name in ["crlf.txt", "filtered.up"] {
        assert_eq!(discard(&repo, &changes.discard_hunk(name, 1).unwrap()), Ok(Ok(())), "{name}");
        assert_eq!(String::from_utf8(bytes(&repo, name)).unwrap(), want, "{name}");
    }
}

#[test]
fn a_new_file_past_those_shown_is_checked_too() {
    let repo = committed();
    for i in 0..205 {
        repo.write(&format!("n{i:03}.txt"), b"n\n");
    }
    let changes = now(&repo);
    let last = changes.unstaged.iter().find(|f| f.path == "n204.txt").unwrap();
    assert!(last.hunks.is_empty() && !last.whole, "listed with no content");
    let d = file_discard(&changes, "n204.txt", DiscardKind::Delete);
    repo.write("n204.txt", b"changed since\n");
    assert_eq!(discard(&repo, &d), Ok(Err(NotDiscarded::Changed)));
    assert_eq!(discard(&repo, &file_discard(&now(&repo), "n204.txt", DiscardKind::Delete)), Ok(Ok(())));
    assert!(!repo.path().join("n204.txt").exists());
}

#[test]
fn names_git_would_read_as_options_or_patterns_are_the_files_they_name() {
    let repo = committed();
    let names = ["-n", "new\nline", "sp ace", "*"];
    for name in names {
        repo.write(name, b"one\n");
    }
    repo.git(&["add", "."]);
    repo.git(&["commit", "-q", "-m", "odd"]);
    for name in names {
        repo.write(name, b"two\n");
    }
    repo.write("-x", b"new\n");
    let changes = now(&repo);
    for name in names {
        assert_eq!(discard(&repo, &file_discard(&changes, name, DiscardKind::Changes)), Ok(Ok(())), "{name:?}");
        assert_eq!(bytes(&repo, name), b"one\n");
    }
    assert_eq!(discard(&repo, &file_discard(&changes, "-x", DiscardKind::Delete)), Ok(Ok(())));
    assert_eq!(repo.says(&["status", "--porcelain"]), "");
}

#[test]
fn what_git_doesnt_list_as_a_plain_change_isnt_offered() {
    let repo = with_lines();
    repo.write("ita.txt", b"i\n");
    repo.git(&["add", "-N", "ita.txt"]);
    let commit = repo.says(&["rev-parse", "HEAD"]);
    repo.git(&["update-index", "--add", "--cacheinfo", &format!("160000,{commit},sub")]);
    repo.git(&["commit", "-q", "-m", "sub"]);
    let nested = repo.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    run_git(&nested, &["init", "-q"]);
    std::fs::write(nested.join("x"), b"x\n").unwrap();
    let raw = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"caf\xe9.txt");
    std::fs::write(repo.path().join(raw), b"latin-1\n").unwrap();
    repo.write("new.txt", b"n\n");
    let changes = now(&repo);
    assert_eq!(changes.discard_file("ita.txt"), Err(NotOffered::IntentToAdd));
    assert_eq!(changes.discard_file("sub"), Err(NotOffered::Submodule));
    assert_eq!(changes.discard_file("nested/"), Err(NotOffered::NestedRepository));
    assert_eq!(changes.discard_file("caf\u{fffd}.txt"), Err(NotOffered::NotUtf8));
    assert_eq!(changes.discard_file("README"), Err(NotOffered::NotListed));
    assert_eq!(changes.discard_hunk("new.txt", 0), Err(NotOffered::NotModified));
    assert_eq!(read(&repo, Compare::Branch).discard_file("new.txt"), Err(NotOffered::NotUncommitted));
}

/// Run git in `dir`, panicking if it fails.
fn run_git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn a_conflict_a_hunk_past_the_last_and_one_the_cut_ended_in_arent_offered() {
    let repo = with_lines();
    repo.write("lines.txt", b"A\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n");
    let mut changes = now(&repo);
    assert_eq!(changes.discard_hunk("lines.txt", 1), Err(NotOffered::NoSuchHunk));
    changes.cut = true;
    changes.unstaged[0].whole = false;
    assert_eq!(changes.discard_hunk("lines.txt", 0), Err(NotOffered::NotReadWhole));
    assert_eq!(changes.discard_file("lines.txt"), Err(NotOffered::NotReadWhole));
    let mut changes = now(&repo);
    changes.work_ids.insert("lines.txt".into(), WorkTree::Unchecked);
    assert_eq!(changes.discard_file("lines.txt"), Err(NotOffered::NotChecked), "its hash failed");
    changes.work_ids.remove("lines.txt");
    changes.cut = true;
    assert_eq!(changes.discard_file("lines.txt"), Err(NotOffered::NotReadWhole), "past a cut: no id");
    let mut changes = now(&repo);
    let conflict = changes.unstaged.remove(0);
    changes.conflicts.push(conflict);
    assert_eq!(changes.discard_file("lines.txt"), Err(NotOffered::Conflict));
}

/// A sparse file of `size` bytes at `name` in `repo`: no disk, read as zeroes.
fn sparse(repo: &Repo, name: &str, size: u64) {
    std::fs::File::create(repo.path().join(name)).unwrap().set_len(size).unwrap();
}

#[test]
fn a_file_too_big_to_check_offers_no_discard_and_the_read_finishes_in_its_time() {
    let repo = committed();
    for i in 0..200 {
        repo.write(&format!("a{i:03}.txt"), b"n\n");
    }
    sparse(&repo, "zz-big.bin", 600 << 20);
    let started = std::time::Instant::now();
    let changes = now(&repo);
    assert!(started.elapsed() < crate::git::READ_TIMEOUT / 2, "{:?}", started.elapsed());
    assert_eq!(changes.work_ids["zz-big.bin"], WorkTree::TooBig);
    assert_eq!(changes.discard_file("zz-big.bin"), Err(NotOffered::TooBig));
    assert!(changes.discard_file("a199.txt").is_ok());
}

#[test]
fn a_read_hashes_at_most_its_budget_and_the_files_past_it_offer_no_discard() {
    let repo = committed();
    for i in 0..200 {
        repo.write(&format!("a{i:03}.txt"), b"n\n");
    }
    let each = 60 << 20;
    for i in 0..20 {
        sparse(&repo, &format!("z{i:02}.bin"), each);
    }
    let changes = now(&repo);
    let hashed = (0..20).filter(|i| matches!(changes.work_ids[&format!("z{i:02}.bin")], WorkTree::File { .. })).count();
    assert_eq!(hashed as u64, work_ids::ID_READ_BUDGET / each, "as many as the budget takes");
    assert_eq!(changes.discard_file("z19.bin"), Err(NotOffered::TooBig));
}

#[test]
fn a_whole_file_discard_checks_its_diff_s_ids_too() {
    let repo = with_lines();
    repo.write("lines.txt", b"A\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n");
    let changes = now(&repo);
    let d = changes.discard_file("lines.txt").unwrap();
    assert!(!d.diff_index.is_empty() && !d.diff_work.is_empty(), "the read carried them");
    // As if the diff was taken from a file other than the one the facts saw.
    let other = Discard { diff_work: "0123456789abcdef0123456789abcdef01234567".into(), ..d.clone() };
    assert_eq!(discard(&repo, &other), Ok(Err(NotDiscarded::Changed)));
    let other = Discard { diff_index: "0123456789abcdef0123456789abcdef01234567".into(), ..d.clone() };
    assert_eq!(discard(&repo, &other), Ok(Err(NotDiscarded::Changed)));
    assert_eq!(bytes(&repo, "lines.txt"), b"A\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n");
    assert!(no_set_aside_copy(&repo), "the moved file was put back");
    assert_eq!(discard(&repo, &d), Ok(Ok(())));
}

/// A repository whose `lines.txt` is committed, then changed in its first
/// and last lines as `work`'s, for a hunk discard of the last change.
fn with_hunks(setup: impl Fn(&Repo), work: &[u8]) -> (Repo, Discard) {
    let repo = with_lines();
    setup(&repo);
    repo.write("lines.txt", work);
    let d = now(&repo).discard_hunk("lines.txt", 1).unwrap_or_else(|why| panic!("{why:?}"));
    (repo, d)
}

/// A discard of a hunk whose file git's filters wouldn't give back is
/// refused, and the file is as it was, every byte.
fn refused_as_not_round_trip(repo: &Repo, d: &Discard, work: &[u8]) {
    assert_eq!(discard(repo, d), Ok(Err(NotDiscarded::NotRoundTrip)));
    assert_eq!(bytes(repo, "lines.txt"), work);
    assert!(no_set_aside_copy(repo));
}

#[test]
fn a_hunk_of_a_crlf_file_that_text_auto_would_make_lf_is_refused() {
    let work = b"A\r\nb\r\nc\r\nd\r\ne\r\nf\r\ng\r\nh\r\ni\r\nj\r\nk\r\nL\r\n";
    let (repo, d) = with_hunks(|repo| repo.write(".gitattributes", b"* text=auto\n"), work);
    refused_as_not_round_trip(&repo, &d, work);
}

#[test]
fn a_hunk_of_an_lf_file_that_autocrlf_would_make_crlf_is_refused() {
    let work = b"A\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nL\n";
    let (repo, d) = with_hunks(|repo| drop(repo.git(&["config", "core.autocrlf", "true"])), work);
    refused_as_not_round_trip(&repo, &d, work);
}

#[test]
fn a_hunk_of_a_file_whose_clean_filter_loses_bytes_is_refused() {
    let lossy = |repo: &Repo| {
        repo.git(&["config", "filter.strip.clean", "sed 's/ *$//'"]);
        repo.git(&["config", "filter.strip.smudge", "cat"]);
        repo.write(".gitattributes", b"*.txt filter=strip\n");
    };
    // Line f's trailing spaces are in no hunk: the filter hides them from the diff.
    let work = b"A\nb\nc\nd\ne\nf   \ng\nh\ni\nj\nk\nL\n";
    let (repo, d) = with_hunks(lossy, work);
    refused_as_not_round_trip(&repo, &d, work);
}

/// `exec` with `line` run first, in the same shell.
fn first(mut exec: Exec, line: &str) -> Exec {
    exec.argv[2] = format!("{line}\n{}", exec.argv[2]);
    exec
}

#[test]
fn a_write_cut_short_by_a_size_limit_leaves_the_file_as_it_was() {
    // Lines alike, so git's compressed objects stay under the limit and
    // only the file's own write passes it.
    let line = "the same line, again and again\n";
    let committed_text = line.repeat(2000);
    let repo = committed();
    repo.write("big.txt", committed_text.as_bytes());
    repo.git(&["add", "big.txt"]);
    repo.git(&["commit", "-q", "-m", "big"]);
    let work = format!("first\n{}last\n", line.repeat(1998));
    repo.write("big.txt", work.as_bytes());
    let changes = now(&repo);
    for d in [file_discard(&changes, "big.txt", DiscardKind::Changes), changes.discard_hunk("big.txt", 1).unwrap()] {
        let out = run(&first(d.exec(repo.path()), "ulimit -f 8"));
        assert!(d.parse(&out).is_err(), "{:?}: {:?}", d.kind(), d.parse(&out));
        assert_eq!(String::from_utf8(bytes(&repo, "big.txt")).unwrap(), work, "{:?}: never half-written", d.kind());
        assert!(no_set_aside_copy(&repo), "{:?}", d.kind());
    }
}

/// A `stat` first on `PATH` that, when the discard looks at its set-aside
/// copy, makes a file appear at `appear` (and, with `change_copy`, changes
/// the copy too), then is the machine's own `stat`.
fn meddling_stat(repo: &Repo, appear: &str, change_copy: bool) -> (std::path::PathBuf, String) {
    let real =
        String::from_utf8(std::process::Command::new("sh").args(["-c", "command -v stat"]).output().unwrap().stdout)
            .unwrap()
            .trim()
            .to_string();
    let bin = repo.path().join(".git/meddling");
    std::fs::create_dir(&bin).unwrap();
    let change = if change_copy { r#"printf x >> "$f";"# } else { "" };
    let appear = repo.path().join(appear);
    let script = format!(
        "#!/bin/sh\nfor f; do case $f in *.yori-discard-*) [ -e '{}' ] || printf 'someone else\\n' > '{}'; {change} esac; done\nexec {real} \"$@\"\n",
        appear.display(),
        appear.display()
    );
    std::fs::write(bin.join("stat"), script).unwrap();
    std::fs::set_permissions(bin.join("stat"), std::fs::Permissions::from_mode(0o755)).unwrap();
    (bin, std::env::var("PATH").unwrap())
}

/// `d`'s exec in `repo` with `bin` first on `path`.
fn meddled(
    repo: &Repo,
    d: &Discard,
    (bin, path): (std::path::PathBuf, String),
) -> Result<Result<(), NotDiscarded>, String> {
    let mut exec = d.exec(repo.path());
    exec.env.push(("PATH".into(), format!("{}:{path}", bin.display())));
    d.parse(&run(&exec))
}

#[test]
fn a_file_appearing_where_the_discarded_one_goes_keeps_the_set_aside_copy_and_names_it() {
    let repo = with_lines();
    let work = b"A\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n";
    repo.write("lines.txt", work);
    let d = file_discard(&now(&repo), "lines.txt", DiscardKind::Changes);
    let Ok(Err(NotDiscarded::Kept { copy, why })) = meddled(&repo, &d, meddling_stat(&repo, "lines.txt", false)) else {
        panic!("not kept")
    };
    assert!(copy.starts_with(".yori-discard-"), "{copy}");
    assert_eq!(bytes(&repo, &copy), work, "the person's file, as it was ({why})");
    assert_eq!(bytes(&repo, "lines.txt"), b"someone else\n", "never written over");
}

#[test]
fn a_set_aside_copy_that_cant_be_put_back_is_kept_and_named() {
    let repo = committed();
    std::fs::create_dir(repo.path().join("dir")).unwrap();
    repo.write("dir/new.txt", b"n\n");
    let d = file_discard(&now(&repo), "dir/new.txt", DiscardKind::Delete);
    let Ok(Err(NotDiscarded::Kept { copy, .. })) = meddled(&repo, &d, meddling_stat(&repo, "dir/new.txt", true)) else {
        panic!("not kept")
    };
    assert!(copy.starts_with("dir/.yori-discard-"), "{copy}");
    assert_eq!(bytes(&repo, &copy), b"n\nx", "the copy, changed while it was aside, kept");
    assert_eq!(bytes(&repo, "dir/new.txt"), b"someone else\n");
}

#[test]
fn a_change_of_mode_only_holds_the_content_to_the_index_s() {
    let repo = with_lines();
    let original = bytes(&repo, "lines.txt");
    let edited = b"agent's edit\n";
    let executable = |repo: &Repo| {
        std::fs::set_permissions(repo.path().join("lines.txt"), std::fs::Permissions::from_mode(0o755)).unwrap()
    };
    repo.write("lines.txt", edited);
    executable(&repo);
    let facts_of_edit = now(&repo).work_ids;
    repo.write("lines.txt", &original);
    let mut mixed = now(&repo);
    assert!(mixed.unstaged[0].old_id.is_none(), "a change of mode only: no ids");
    // The read's facts taken while the file was edited, its diff once it was back.
    mixed.work_ids = facts_of_edit;
    repo.write("lines.txt", edited);
    let d = file_discard(&mixed, "lines.txt", DiscardKind::Changes);
    assert_eq!(discard(&repo, &d), Ok(Err(NotDiscarded::Changed)));
    assert_eq!(bytes(&repo, "lines.txt"), edited);
}

#[test]
fn a_tracked_file_now_a_folder_is_not_a_file() {
    let repo = committed();
    std::fs::remove_file(repo.path().join("README")).unwrap();
    std::fs::create_dir(repo.path().join("README")).unwrap();
    repo.write("README/inside.txt", b"i\n");
    assert_eq!(now(&repo).discard_file("README"), Err(NotOffered::NotAFile));
}

#[test]
fn a_utf_8_name_with_its_own_replacement_character_is_offered() {
    let repo = committed();
    repo.write("real\u{fffd}.txt", b"r\n");
    let d = file_discard(&now(&repo), "real\u{fffd}.txt", DiscardKind::Delete);
    assert_eq!(discard(&repo, &d), Ok(Ok(())));
    assert!(!repo.path().join("real\u{fffd}.txt").exists());
}

#[test]
fn a_file_in_a_folder_and_a_symlink_go_back_through_the_index_s_copy_beside_them() {
    let repo = committed();
    std::fs::create_dir_all(repo.path().join("a/b")).unwrap();
    repo.write("a/b/file.txt", b"one\n");
    symlink("file.txt", repo.path().join("a/b/link")).unwrap();
    repo.git(&["add", "."]);
    repo.git(&["commit", "-q", "-m", "nested"]);
    repo.write("a/b/file.txt", b"two\n");
    std::fs::remove_file(repo.path().join("a/b/link")).unwrap();
    symlink("elsewhere", repo.path().join("a/b/link")).unwrap();
    let changes = now(&repo);
    for name in ["a/b/file.txt", "a/b/link"] {
        assert_eq!(discard(&repo, &file_discard(&changes, name, DiscardKind::Changes)), Ok(Ok(())), "{name}");
    }
    assert_eq!(bytes(&repo, "a/b/file.txt"), b"one\n");
    assert_eq!(std::fs::read_link(repo.path().join("a/b/link")).unwrap(), Path::new("file.txt"));
    assert_eq!(repo.says(&["status", "--porcelain", "-uall"]), "", "no copy or folder left beside them");
}
