use super::*;
use crate::scratch::{Scratch, git as test_git};

fn names(paths: &[PathBuf], repo: &Path) -> Vec<String> {
    let git_dir = repo.join(".git");
    paths.iter().map(|p| p.strip_prefix(&git_dir).unwrap().display().to_string()).collect()
}

#[test]
fn a_branch_checkout_watches_head_and_the_branches_folder() {
    let scratch = Scratch::new("watch-branch");
    let repo = scratch.repository("source", &[("a", b"a\n", false)]);
    let watched = watched_paths(&repo).unwrap();
    assert_eq!(names(&watched, &repo), ["HEAD", "refs/heads"]);
}

#[test]
fn packed_refs_are_watched_once_they_exist() {
    let scratch = Scratch::new("watch-packed");
    let repo = scratch.repository("source", &[("a", b"a\n", false)]);
    test_git(&repo, &["pack-refs", "--all"]);
    let watched = watched_paths(&repo).unwrap();
    assert_eq!(names(&watched, &repo), ["HEAD", "packed-refs", "refs/heads"]);
}
