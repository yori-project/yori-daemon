use super::*;

const A: &str = "1111111111111111111111111111111111111111";
const B: &str = "2222222222222222222222222222222222222222";
const L: &str = "3333333333333333333333333333333333333333";

/// A batch's body: its paths, their kind letters, then `ids`.
fn body(paths: &[&str], kinds: &str, ids: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for p in paths {
        out.extend_from_slice(p.as_bytes());
        out.push(0);
    }
    out.extend_from_slice(kinds.as_bytes());
    out.push(0);
    out.extend_from_slice(ids.as_bytes());
    out
}

#[test]
fn each_kind_letter_is_what_the_read_found_with_its_id_in_order() {
    let paths = ["a.rs", "run.sh", "link", "gone", "nested/", "fifo", "huge.bin", "odd"];
    let ids = format!("{A}\n{B}\n.\n{L}\n");
    let batch = body(&paths, "fxl-d?Bu", &ids);
    let found = parse_batch(&batch);
    let want = [
        WorkTree::File { id: A.into(), executable: false },
        WorkTree::File { id: B.into(), executable: true },
        WorkTree::Link { id: L.into() },
        WorkTree::Gone,
        WorkTree::Folder,
        WorkTree::Special,
        WorkTree::TooBig,
        WorkTree::Unchecked,
    ];
    assert_eq!(found, paths.iter().map(|p| p.as_bytes()).zip(want).collect::<Vec<_>>());
}

#[test]
fn ids_that_dont_number_their_files_give_none_an_id() {
    // A file went between its listing and its hash: one id short.
    let batch = body(&["a", "b", "l"], "ffl", &format!("{A}\n.\n{L}\n"));
    let found = parse_batch(&batch);
    assert_eq!(found[0].1, WorkTree::Unchecked);
    assert_eq!(found[1].1, WorkTree::Unchecked);
    assert_eq!(found[2].1, WorkTree::Link { id: L.into() }, "the symlinks' own count holds");
    // A symlink whose hash failed says `x`.
    let batch = body(&["l"], "l", ".\nx\n");
    let found = parse_batch(&batch);
    assert_eq!(found[0].1, WorkTree::Unchecked);
}

#[test]
fn a_batch_with_no_ids_or_cut_short_gives_its_paths_and_nothing_of_them() {
    // Not a read of what isn't committed: kinds only.
    let batch = body(&["a", "b"], "rr", "");
    let found = parse_batch(&batch);
    assert!(found.iter().all(|(_, f)| *f == WorkTree::Unchecked));
    // Cut in the middle of the second path: the first only.
    let found = parse_batch(b"first\0sec");
    assert_eq!(found, [(&b"first"[..], WorkTree::Unchecked)]);
    // Cut in the kinds.
    let found = parse_batch(b"first\0second\0f");
    assert_eq!(found.len(), 2);
    assert!(found.iter().all(|(_, f)| *f == WorkTree::Unchecked));
}

#[test]
fn a_listed_batch_lists_its_new_files_but_not_the_gone_ones() {
    let mut changes = Changes::default();
    section(b"listed", &body(&["new.txt", "went"], "f-", &format!("{A}\n.\n")), &mut changes);
    let files = &changes.status.files;
    assert_eq!(files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["new.txt"]);
    assert_eq!(files[0].kind, FileKind::New);
    assert_eq!(changes.work_ids.len(), 1, "nor its facts");
    section(b"work", &body(&["deleted.rs"], "-", ".\n"), &mut changes);
    assert_eq!(changes.status.files.len(), 1, "the tracked files are the status's");
    assert_eq!(changes.work_ids["deleted.rs"], WorkTree::Gone);
}
