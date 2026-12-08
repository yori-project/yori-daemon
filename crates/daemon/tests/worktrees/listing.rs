//! `Worktrees`: what the daemon finds under its home and tells of each
//! worktree, to an Owner of the machine only.

use super::harness::{COMMITTED, Conn, Scratch, WAIT, counts_of, daemon, facts, isolated, refused};
use crate::support::eventually;
use yori_daemon::Grant;
use yori_proto::{AgainstDefault, ClientMsg, ComparedWith, Head, Role, ServerMsg, WorktreeFacts, WorktreeState};

/// The birth time of a linked worktree's record, where the file system
/// keeps one: what the daemon must say it was made at.
fn record_born(scratch: &Scratch, repository: &str, record: &str) -> Option<u64> {
    let record = scratch.home().join(repository).join(".git/worktrees").join(record);
    let born = std::fs::metadata(record).unwrap().created().ok()?;
    Some(born.duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64)
}

#[test]
fn an_owner_is_listed_every_repository_under_the_home_with_each_worktrees_facts() {
    isolated(async {
        let scratch = Scratch::new();
        scratch.repository("work/api");
        // A linked worktree one commit ahead and one behind, with a change
        // not committed and a new file.
        scratch.worktree("work/api", "work/api-links", "feat/links");
        scratch.write("work/api-links/links.rs", "a\nb\nc\n");
        scratch.commit("work/api-links", "links");
        scratch.write("work/api/README.md", "one\ntwo\n");
        scratch.commit("work/api", "second");
        scratch.write("work/api-links/README.md", "one\nmore\n");
        scratch.write("work/api-links/notes.txt", "new\n");
        // One locked on no branch, one whose folder is gone, and a repository
        // with no commit at all.
        scratch.git("work/api", &["worktree", "add", "-q", "--detach", &scratch.at("pinned")]);
        scratch.git("work/api", &["worktree", "lock", &scratch.at("pinned")]);
        scratch.worktree("work/api", "lost", "feat/lost");
        std::fs::remove_dir_all(scratch.home().join("lost")).unwrap();
        scratch.git("empty", &["init", "-q"]);
        let head = scratch.git("work/api", &["rev-parse", "HEAD"]);

        let d = daemon(&scratch).await;
        let mut owner = Conn::before_sizes(&d, Grant::Machine).await;
        let in_links = owner.terminal_in(&scratch.home().join("work/api-links")).await;
        let in_main = owner.terminal_in(&scratch.home().join("work/api")).await;
        owner.terminal_in(&scratch.home().join("work")).await;

        let listed = owner.worktrees().await;
        assert!(listed.searched_at > COMMITTED * 1000 && !listed.cut);
        // By main checkout: the linked worktrees the search found too are no
        // repositories of their own.
        assert_eq!(listed.paths(), [scratch.at("empty"), scratch.at("work/api")]);
        let api = listed.repository(&scratch.at("work/api"));
        assert_eq!((api.default_branch.as_deref(), api.bare), (Some("main"), false));
        // The main checkout first, then the linked ones as git orders them.
        assert_eq!((api.worktrees.len(), api.worktrees[0].path.as_str()), (4, scratch.at("work/api").as_str()));
        let main = &api.worktrees[0];
        let [links, pinned, lost] =
            ["work/api-links", "pinned", "lost"].map(|w| listed.worktree(&scratch.at(w)).unwrap());
        let level = AgainstDefault { ahead: 0, behind: 0, files_changed: 0, insertions: 0, deletions: 0 };

        assert_eq!((main.main, &main.head), (true, &Head::Branch("main".into())));
        assert_eq!((main.made_at, facts(main).last_commit_at), (None, Some(COMMITTED * 1000)));
        assert_eq!((counts_of(main), facts(main).uncommitted, &main.terminals[..]), (Some(level), 0, &[in_main][..]));

        assert_eq!((links.main, &links.head), (false, &Head::Branch("feat/links".into())));
        assert_eq!((links.locked, links.gone), (false, false));
        assert_eq!(links.made_at, record_born(&scratch, "work/api", "api-links"));
        // From the merge base to the working tree: the file committed (3
        // lines) and the line not committed; the new file is no difference.
        let against = AgainstDefault { ahead: 1, behind: 1, files_changed: 2, insertions: 4, deletions: 0 };
        assert_eq!((counts_of(links), facts(links).uncommitted), (Some(against), 2));
        // Compared with the very commit the counts are from: where it left `main`.
        let left_main_at = scratch.git("work/api", &["merge-base", "main", "feat/links"]);
        let merge_base = ComparedWith::MergeBase { branch: "main".into(), commit: left_main_at, counts: against };
        assert_eq!(facts(links).compared_with, merge_base);
        assert_eq!(links.terminals, [in_links]);

        assert_eq!((&pinned.head, pinned.locked, pinned.gone), (&Head::Detached(head), true, false));
        assert_eq!((counts_of(pinned), facts(pinned).uncommitted), (Some(level), 0));
        assert_eq!((&lost.head, lost.locked, lost.gone), (&Head::Branch("feat/lost".into()), false, true));
        assert_eq!(
            (counts_of(lost), facts(lost).uncommitted, facts(lost).last_commit_at),
            (Some(level), 0, Some(COMMITTED * 1000))
        );
        assert_eq!(lost.made_at, record_born(&scratch, "work/api", "lost"));

        let empty = listed.repository(&scratch.at("empty"));
        assert_eq!(empty.default_branch, None);
        let [only] = &empty.worktrees[..] else { panic!("{empty:?}") };
        assert_eq!((only.main, &only.head), (true, &Head::Branch("main".into())));
        // A branch with no commit is compared with nothing.
        assert_eq!((facts(only).last_commit_at, &facts(only).compared_with), (None, &ComparedWith::Nothing));
    });
}

#[test]
fn the_default_branch_is_the_one_origin_names_else_main_else_master() {
    isolated(async {
        let scratch = Scratch::new();
        // `origin/HEAD` names `trunk`, though `main` and `master` exist too.
        scratch.repository("named");
        for branch in ["master", "trunk"] {
            scratch.git("named", &["branch", branch]);
        }
        scratch.git("named", &["update-ref", "refs/remotes/origin/trunk", "HEAD"]);
        scratch.git("named", &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/trunk"]);
        // Only `master`, and neither.
        scratch.repository("old");
        scratch.git("old", &["branch", "-m", "main", "master"]);
        scratch.repository("other");
        scratch.git("other", &["branch", "-m", "main", "develop"]);

        let d = daemon(&scratch).await;
        let listed = Conn::before_sizes(&d, Grant::Machine).await.worktrees().await;
        let default_of = |name: &str| listed.repository(&scratch.at(name)).default_branch.clone();
        assert_eq!(default_of("named").as_deref(), Some("origin/trunk"));
        assert_eq!(default_of("old").as_deref(), Some("master"));
        assert_eq!(default_of("other"), None);
        // With no default branch, a worktree is compared with its own commit.
        assert_eq!(facts(&listed.repository(&scratch.at("other")).worktrees[0]).compared_with, ComparedWith::Head);
    });
}

#[test]
fn only_an_owner_of_the_machine_is_listed_its_worktrees() {
    isolated(async {
        let scratch = Scratch::new();
        scratch.repository("api");
        let d = daemon(&scratch).await;
        let mut owner = Conn::before_sizes(&d, Grant::Machine).await;
        owner.terminal_in(&scratch.home().join("api")).await;
        let session = d.session_id("api").unwrap();
        // A viewer, an editor and even an Owner of that one session.
        for role in [Role::Viewer, Role::Editor, Role::Owner] {
            let mut member = Conn::before_sizes(&d, Grant::sessions([(session, role)])).await;
            let answer = member.ask(|id| ClientMsg::Worktrees { id }).await;
            assert_eq!(refused(&answer), "only an owner of this machine can list worktrees", "{role:?}");
        }
        // Nothing was searched for them: the daemon keeps nothing found.
        assert!(!scratch.home().join("../yori/state/worktrees.json").exists());
    });
}

#[test]
fn reading_never_rewrites_a_worktrees_index() {
    isolated(async {
        let scratch = Scratch::new();
        scratch.repository("api");
        // The file's times no longer match the index: a status that may
        // write refreshes the index.
        let index = scratch.home().join("api/.git/index");
        let before = std::fs::read(&index).unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(scratch.home().join("api/README.md"))
            .unwrap()
            .set_modified(later)
            .unwrap();

        let d = daemon(&scratch).await;
        let listed = Conn::before_sizes(&d, Grant::Machine).await.worktrees().await;
        assert_eq!(facts(&listed.repository(&scratch.at("api")).worktrees[0]).uncommitted, 0);
        assert_eq!(std::fs::read(&index).unwrap(), before, "the daemon's read wrote the index");
        // The same status with optional locks on does write it: the check above can fail.
        scratch.git("api", &["status"]);
        assert_ne!(std::fs::read(&index).unwrap(), before);
    });
}

#[test]
fn a_repository_made_later_shows_after_the_next_search_and_one_gone_is_dropped() {
    isolated(async {
        // The search's age on the short timers: a second.
        yori_proto::timers::use_short();
        let scratch = Scratch::new();
        scratch.repository("api");
        scratch.repository("old");
        let d = daemon(&scratch).await;
        let mut owner = Conn::before_sizes(&d, Grant::Machine).await;
        let first = owner.worktrees().await;
        assert_eq!(first.paths(), [scratch.at("api"), scratch.at("old")]);
        let kept = scratch.home().join("../yori/state/worktrees.json");
        assert!(std::fs::read_to_string(&kept).unwrap().contains(&scratch.at("old")), "kept in the state folder");

        // A worktree made in a repository it knows shows in the very next
        // answer, whatever the search's age; a repository gone is dropped at once.
        scratch.worktree("api", "api-fix", "fix");
        std::fs::remove_dir_all(scratch.home().join("old")).unwrap();
        let next = owner.worktrees().await;
        assert_eq!(next.paths(), [scratch.at("api")]);
        assert!(next.worktree(&scratch.at("api-fix")).is_some());
        assert!(!std::fs::read_to_string(&kept).unwrap().contains(&scratch.at("old")), "forgotten in the state folder");

        // A new repository shows once an ask has found the search old and
        // the search it started has ended: in an answer after that.
        scratch.repository("deep/down/web");
        let shown = eventually(WAIT, async || {
            let listed = owner.worktrees().await;
            if listed.paths().contains(&scratch.at("deep/down/web").as_str()) {
                Ok(listed)
            } else {
                Err(listed.searched_at)
            }
        });
        let shown = shown.await.expect("the new repository never showed");
        assert!(shown.searched_at > first.searched_at);
    });
}

/// A read in the home's repository `repository` that found `against`
/// its `main` (their merge base is `main`'s own commit) and `uncommitted`
/// entries, last committed to when every test commit is made.
fn read(scratch: &Scratch, repository: &str, against: AgainstDefault, uncommitted: u32) -> WorktreeState {
    let compared_with = ComparedWith::MergeBase {
        branch: "main".into(),
        commit: scratch.git(repository, &["rev-parse", "main"]),
        counts: against,
    };
    WorktreeState::Read(WorktreeFacts { last_commit_at: Some(COMMITTED * 1000), compared_with, uncommitted })
}

#[test]
fn a_worktree_git_cant_read_is_told_as_unreadable_with_gits_reason_and_the_others_as_they_are() {
    isolated(async {
        let scratch = Scratch::new();
        scratch.repository("api");
        scratch.worktree("api", "api-good", "good");
        scratch.worktree("api", "api-broken", "broken");
        // Its index is no index.
        scratch.write("api/.git/worktrees/api-broken/index", "not an index at all");
        let d = daemon(&scratch).await;
        let mut owner = Conn::before_sizes(&d, Grant::Machine).await;

        let listed = owner.worktrees().await;
        let api = listed.repository(&scratch.at("api"));
        assert_eq!(api.worktrees.len(), 3, "its repository and its other worktrees are still told");
        let level = AgainstDefault { ahead: 0, behind: 0, files_changed: 0, insertions: 0, deletions: 0 };
        assert_eq!(api.worktrees[0].state, read(&scratch, "api", level, 0));
        assert_eq!(listed.worktree(&scratch.at("api-good")).unwrap().state, read(&scratch, "api", level, 0));
        // What git listed of it is told; what it couldn't read is said.
        let broken = listed.worktree(&scratch.at("api-broken")).unwrap();
        assert_eq!((&broken.head, broken.gone, broken.main), (&Head::Branch("broken".into()), false, false));
        let WorktreeState::Unreadable { reason } = &broken.state else { panic!("it was read: {broken:?}") };
        assert!(reason.contains("index") && !reason.contains('\n') && !reason.starts_with("fatal"), "{reason}");
    });
}

#[test]
fn a_bare_repositorys_worktrees_are_listed_under_it_with_no_main_checkout() {
    isolated(async {
        let scratch = Scratch::new();
        // A bare repository beside its worktrees, cloned from one outside the home.
        scratch.repository("../seed");
        scratch.git("store", &["clone", "-q", "--bare", &scratch.at("../seed"), "api.git"]);
        scratch.git("store/api.git", &["worktree", "add", "-q", "-b", "fix", &scratch.at("store/fix")]);
        scratch.write("store/fix/fix.rs", "fixed\n");
        let d = daemon(&scratch).await;
        let listed = Conn::before_sizes(&d, Grant::Machine).await.worktrees().await;

        assert_eq!(listed.paths(), [scratch.at("store/api.git")]);
        let api = &listed.repositories[0];
        assert_eq!((api.bare, api.default_branch.as_deref()), (true, Some("main")));
        let [fix] = &api.worktrees[..] else { panic!("{api:?}") };
        assert_eq!(
            (fix.path.as_str(), fix.main, &fix.head),
            (scratch.at("store/fix").as_str(), false, &Head::Branch("fix".into()))
        );
        let level = AgainstDefault { ahead: 0, behind: 0, files_changed: 0, insertions: 0, deletions: 0 };
        assert_eq!(fix.state, read(&scratch, "store/api.git", level, 1));
    });
}

#[test]
fn reading_runs_no_program_a_repositorys_config_names_and_counts_new_files_whatever_it_says() {
    isolated(async {
        let scratch = Scratch::new();
        scratch.repository("api");
        // A file system monitor, a diff program and a text converter of
        // the repository's own, each saying when it is run; and new files
        // hidden from its status.
        let told = scratch.program("told", "echo ran >> \"$(dirname \"$0\")/ran\"\nexit 1\n");
        let told = told.to_str().unwrap();
        for setting in ["core.fsmonitor", "diff.external", "diff.told.textconv"] {
            scratch.git("api", &["config", setting, told]);
        }
        scratch.git("api", &["config", "status.showUntrackedFiles", "no"]);
        scratch.write("api/.gitattributes", "*.md diff=told\n");
        scratch.write("api/README.md", "one\nmore\n");

        let d = daemon(&scratch).await;
        let listed = Conn::before_sizes(&d, Grant::Machine).await.worktrees().await;
        let changed = AgainstDefault { ahead: 0, behind: 0, files_changed: 1, insertions: 1, deletions: 0 };
        // The changed file and the new one.
        assert_eq!(listed.repository(&scratch.at("api")).worktrees[0].state, read(&scratch, "api", changed, 2));
        let ran = std::path::Path::new(told).with_file_name("ran");
        assert!(!ran.exists(), "a program of the repository's was run: {:?}", std::fs::read_to_string(&ran));
        // The same status as git runs it by itself does run the monitor: the check above can fail.
        scratch.git("api", &["status"]);
        assert!(ran.exists());
    });
}

#[test]
fn a_repository_that_cant_be_looked_at_for_now_is_still_known() {
    use std::os::unix::fs::PermissionsExt as _;
    isolated(async {
        let scratch = Scratch::new();
        scratch.repository("disk/api");
        let d = daemon(&scratch).await;
        let mut owner = Conn::before_sizes(&d, Grant::Machine).await;
        assert_eq!(owner.worktrees().await.paths(), [scratch.at("disk/api")]);
        // Its folder can't be entered: whether it still holds `.git` can't be told.
        let disk = scratch.home().join("disk");
        std::fs::set_permissions(&disk, std::fs::Permissions::from_mode(0o000)).unwrap();
        let hidden = owner.worktrees().await;
        std::fs::set_permissions(&disk, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(hidden.repositories.is_empty());
        // No search since (the last is seconds old): it was never forgotten.
        let back = owner.worktrees().await;
        assert_eq!((back.paths(), back.searched_at), (vec![scratch.at("disk/api").as_str()], hidden.searched_at));
    });
}

#[test]
fn a_daemon_handing_over_refuses_both_requests() {
    isolated(async {
        let scratch = Scratch::new();
        scratch.repository("api");
        scratch.worktree("api", "api-fix", "fix");
        let d = daemon(&scratch).await;
        let mut owner = Conn::before_sizes(&d, Grant::Machine).await;
        let mut late = Conn::before_sizes(&d, Grant::Machine).await;
        let successor = yori_daemon::version::info("bbbbbbbbbbbb");
        let handed = owner.ask(|id| ClientMsg::Handover { id, successor, force: false, check: false }).await;
        assert!(matches!(handed, ServerMsg::HandoverOk { .. }), "{handed:?}");
        let restarting = "the daemon is restarting; try again in a moment";
        assert_eq!(refused(&late.ask(|id| ClientMsg::Worktrees { id }).await), restarting);
        assert_eq!(refused(&late.remove(&scratch.at("api-fix"), true, true).await), restarting);
        assert!(scratch.home().join("api-fix").exists());
    });
}
