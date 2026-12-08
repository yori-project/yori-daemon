//! `RemoveWorktree`: only a linked worktree the daemon lists, for an Owner
//! of the machine; git's refusals come back in its words with nothing
//! changed, and a branch is deleted only when git finds it merged.

use super::harness::{Conn, Scratch, daemon, isolated, refused};
use yori_daemon::Grant;
use yori_proto::{BranchOutcome, Role, ServerMsg};

/// A repository `api` with a linked worktree `api-fix` on `fix`, one
/// commit ahead of `main`.
fn api_with_a_fix() -> Scratch {
    let scratch = Scratch::new();
    scratch.repository("api");
    scratch.worktree("api", "api-fix", "fix");
    scratch.write("api-fix/fix.rs", "fixed\n");
    scratch.commit("api-fix", "fix");
    scratch
}

fn removed(answer: ServerMsg) -> BranchOutcome {
    match answer {
        ServerMsg::WorktreeRemoved { branch, .. } => branch,
        other => panic!("expected the worktree removed, got {other:?}"),
    }
}

fn branches(scratch: &Scratch) -> String {
    scratch.git("api", &["branch", "--format=%(refname:short)"])
}

#[test]
fn only_an_owner_of_the_machine_removes_a_worktree() {
    isolated(async {
        let scratch = api_with_a_fix();
        let d = daemon(&scratch).await;
        let mut owner = Conn::before_sizes(&d, Grant::Machine).await;
        owner.terminal_in(&scratch.home().join("api")).await;
        let session = d.session_id("api").unwrap();
        for role in [Role::Viewer, Role::Editor, Role::Owner] {
            let mut member = Conn::before_sizes(&d, Grant::sessions([(session, role)])).await;
            let answer = member.remove(&scratch.at("api-fix"), true, true).await;
            assert_eq!(refused(&answer), "only an owner of this machine can remove worktrees", "{role:?}");
        }
        assert!(scratch.home().join("api-fix/fix.rs").exists());
        assert!(owner.worktrees().await.worktree(&scratch.at("api-fix")).is_some());
    });
}

#[test]
fn a_main_checkout_and_a_folder_the_daemon_doesnt_list_are_never_removed() {
    isolated(async {
        let scratch = api_with_a_fix();
        // A repository outside the home, with a worktree of its own: not listed.
        scratch.git("../outside", &["init", "-q"]);
        scratch.write("../outside/file", "kept\n");
        scratch.commit("../outside", "first");
        scratch.git("../outside", &["worktree", "add", "-q", "-b", "side", &scratch.at("../outside-side")]);
        scratch.write("plain/file", "kept\n");
        let d = daemon(&scratch).await;
        let mut owner = Conn::before_sizes(&d, Grant::Machine).await;

        let main = scratch.at("api");
        let answer = owner.remove(&main, true, true).await;
        assert_eq!(
            refused(&answer),
            format!("{main} is a repository's main checkout: only a linked worktree can be removed")
        );
        for unlisted in
            [scratch.at("plain"), scratch.at("../outside-side"), scratch.at("api-fix/"), "api-fix".to_string()]
        {
            let answer = owner.remove(&unlisted, true, true).await;
            assert_eq!(refused(&answer), format!("{unlisted} isn't a linked worktree this machine lists"));
        }
        for kept in ["api/README.md", "api-fix/fix.rs", "plain/file", "../outside-side/file"] {
            assert!(scratch.home().join(kept).exists(), "{kept} is gone");
        }
        assert_eq!(branches(&scratch), "fix\nmain");
    });
}

#[test]
fn what_git_refuses_stays_until_forced_and_a_lock_refuses_even_then() {
    isolated(async {
        let scratch = api_with_a_fix();
        scratch.write("api-fix/draft.txt", "not committed\n");
        scratch.worktree("api", "api-held", "held");
        scratch.git("api", &["worktree", "lock", &scratch.at("api-held")]);
        let d = daemon(&scratch).await;
        let mut owner = Conn::before_sizes(&d, Grant::Machine).await;
        let (fix, held) = (scratch.at("api-fix"), scratch.at("api-held"));

        // Git's reason, and nothing changed.
        let answer = owner.remove(&fix, false, true).await;
        assert_eq!(refused(&answer), format!("'{fix}' contains modified or untracked files, use --force to delete it"));
        assert!(scratch.home().join("api-fix/draft.txt").exists());
        assert_eq!(branches(&scratch), "fix\nheld\nmain");
        assert!(owner.worktrees().await.worktree(&fix).is_some());

        // Forced, it goes; its branch isn't asked about.
        assert_eq!(removed(owner.remove(&fix, true, false).await), BranchOutcome::NotAsked);
        assert!(!scratch.home().join("api-fix").exists());
        assert!(owner.worktrees().await.worktree(&fix).is_none());
        assert_eq!(branches(&scratch), "fix\nheld\nmain");

        // A locked one is refused, forced or not.
        for force in [false, true] {
            let answer = owner.remove(&held, force, false).await;
            assert!(refused(&answer).starts_with("cannot remove a locked working tree"), "{answer:?}");
        }
        assert!(scratch.home().join("api-held").exists());
    });
}

#[test]
fn a_merged_branch_is_deleted_when_asked_and_an_unmerged_one_kept_with_gits_reason() {
    isolated(async {
        let scratch = api_with_a_fix();
        scratch.worktree("api", "api-done", "done");
        scratch.git("api", &["worktree", "add", "-q", "--detach", &scratch.at("api-pinned")]);
        let d = daemon(&scratch).await;
        let mut owner = Conn::before_sizes(&d, Grant::Machine).await;

        // `done` has nothing `main` lacks: deleted.
        let done = removed(owner.remove(&scratch.at("api-done"), false, true).await);
        assert_eq!(done, BranchOutcome::Deleted { branch: "done".into() });
        // `fix` has a commit `main` lacks: the worktree goes, the branch stays.
        let BranchOutcome::Kept { branch, reason } = removed(owner.remove(&scratch.at("api-fix"), false, true).await)
        else {
            panic!("the unmerged branch wasn't kept")
        };
        assert_eq!(branch, "fix");
        assert!(reason.to_lowercase().contains("the branch 'fix' is not fully merged"), "{reason}");
        assert!(!reason.contains('\n') && !reason.contains("hint"), "{reason}");
        // One on no branch has none to delete.
        assert_eq!(removed(owner.remove(&scratch.at("api-pinned"), false, true).await), BranchOutcome::NotAsked);

        assert_eq!(branches(&scratch), "fix\nmain");
        for gone in ["api-done", "api-fix", "api-pinned"] {
            assert!(!scratch.home().join(gone).exists(), "{gone} is still there");
        }
        let listed = owner.worktrees().await;
        assert_eq!(listed.repository(&scratch.at("api")).worktrees.len(), 1, "only the main checkout is left");
    });
}

#[test]
fn a_worktree_whose_folder_is_gone_is_cleaned_up_the_same_way() {
    isolated(async {
        let scratch = api_with_a_fix();
        std::fs::remove_dir_all(scratch.home().join("api-fix")).unwrap();
        let d = daemon(&scratch).await;
        let mut owner = Conn::before_sizes(&d, Grant::Machine).await;
        let fix = scratch.at("api-fix");
        assert!(owner.worktrees().await.worktree(&fix).is_some_and(|w| w.gone));
        assert_eq!(removed(owner.remove(&fix, false, false).await), BranchOutcome::NotAsked);
        assert!(owner.worktrees().await.worktree(&fix).is_none(), "git's record of it is gone");
        assert!(!scratch.home().join("api/.git/worktrees/api-fix").exists());
    });
}

#[test]
fn a_bare_repositorys_worktree_is_removed_and_the_bare_repository_itself_never() {
    isolated(async {
        let scratch = Scratch::new();
        scratch.repository("../seed");
        scratch.git("store", &["clone", "-q", "--bare", &scratch.at("../seed"), "api.git"]);
        scratch.git("store/api.git", &["worktree", "add", "-q", "-b", "fix", &scratch.at("store/fix")]);
        let d = daemon(&scratch).await;
        let mut owner = Conn::before_sizes(&d, Grant::Machine).await;

        let bare = scratch.at("store/api.git");
        let answer = owner.remove(&bare, true, true).await;
        assert_eq!(refused(&answer), format!("{bare} is a bare repository: only a linked worktree can be removed"));
        assert!(scratch.home().join("store/api.git/HEAD").exists());
        // Git runs in the bare repository: the worktree goes, and its merged branch.
        let fix = removed(owner.remove(&scratch.at("store/fix"), false, true).await);
        assert_eq!(fix, BranchOutcome::Deleted { branch: "fix".into() });
        assert!(!scratch.home().join("store/fix").exists());
        assert_eq!(scratch.git("store/api.git", &["branch", "--format=%(refname:short)"]), "main");
    });
}

#[test]
fn a_worktree_git_cant_read_is_refused_in_gits_words_then_removed_when_forced() {
    isolated(async {
        let scratch = api_with_a_fix();
        scratch.write("api/.git/worktrees/api-fix/index", "no index");
        let d = daemon(&scratch).await;
        let mut owner = Conn::before_sizes(&d, Grant::Machine).await;
        let fix = scratch.at("api-fix");
        let answer = owner.remove(&fix, false, false).await;
        assert!(refused(&answer).contains("index file smaller than expected"), "{answer:?}");
        assert!(scratch.home().join("api-fix/fix.rs").exists());
        assert_eq!(removed(owner.remove(&fix, true, false).await), BranchOutcome::NotAsked);
        assert!(owner.worktrees().await.worktree(&fix).is_none());
    });
}
