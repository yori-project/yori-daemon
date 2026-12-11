//! Hunks of files with filters and line endings: discarded only where git
//! gives the file's bytes back.

use super::*;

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
