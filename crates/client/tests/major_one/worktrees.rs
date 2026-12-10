//! A machine's worktrees through the client in major 1: listed, with
//! their sizes once measured, and one removed with its branch, which a
//! list asked for afterwards is after.

use super::in_major_one;
use crate::support::{Machine, within};
use crate::worktrees::git;
use yori_client::worktrees::{BranchOutcome, Removal};

#[tokio::test]
async fn an_owner_in_major_one_lists_worktrees_and_removes_one_with_its_branch() {
    let m = Machine::new();
    let api = m.home.join("src/api");
    let links = m.home.join("src/api-links");
    std::fs::create_dir_all(&api).unwrap();
    git(&api, &["init", "-q"]);
    std::fs::write(api.join("README.md"), "one\n").unwrap();
    git(&api, &["add", "-A"]);
    git(&api, &["commit", "-q", "-m", "first"]);
    git(&api, &["worktree", "add", "-q", "-b", "feat/links", links.to_str().unwrap()]);
    let one = in_major_one(&m, "alice").await;

    let answer = within("listing the worktrees", one.worktrees()).await.expect("listed");
    let listed = within("their sizes", answer.measured.list()).await.expect("the list never came again");
    let [repository] = &listed.repositories[..] else { panic!("{listed:?}") };
    let [linked] = &repository.worktrees[..] else { panic!("{repository:?}") };
    assert!(linked.size.bytes().is_some() && linked.has_nothing_to_lose(), "{linked:?}");

    let removal = Removal { force: false, delete_branch: true };
    let removed = within("removing it", one.remove_worktree(&linked.path, removal)).await.expect("removed");
    assert_eq!(removed.branch, BranchOutcome::Deleted { branch: "feat/links".into() });
    assert!(!links.exists() && !listed.is_after(&removed));
    let again = within("listing them again", one.worktrees()).await.expect("listed");
    assert!(again.list.is_after(&removed) && again.list.repositories.is_empty(), "{:?}", again.list);
}
