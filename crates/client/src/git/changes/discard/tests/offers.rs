//! What a read offers to discard, and why it offers nothing else.

use super::*;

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
