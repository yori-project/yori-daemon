//! A discard refused, nothing lost, when the file, its index entry or its
//! diff's ids aren't the read's any more.

use super::*;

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
