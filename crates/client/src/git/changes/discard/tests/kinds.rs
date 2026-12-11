//! What each kind of discard writes: a changed file, a mode, a binary file,
//! a symlink and a change of type back from the index; a new file deleted;
//! a deleted file restored; a hunk taken out; any name the file it names.

use super::*;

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
