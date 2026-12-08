//! A machine's worktrees through the client crate: [`Client::worktrees`] and
//! [`Client::remove_worktree`] against a real daemon in a scratch home, and
//! against a daemon a test plays, which is never asked when it is too old to
//! say `"worktree-sizes"`.

use crate::support::{Machine, within};
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use yori_client::fake::{self, proto};
use yori_client::worktrees::{
    AgainstDefault, BranchOutcome, ComparedWith, DiskSize, Facts, Generation, Head, Removal, State, Worktrees,
};
use yori_client::{Error, Feature, Size, StartTerminal, TerminalId};

/// Run `git <args>` in `folder`, with no one's own git settings.
fn git(folder: &Path, args: &[&str]) {
    let ran = Command::new("git")
        .current_dir(folder)
        .args(["-c", "init.defaultBranch=main", "-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(ran.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&ran.stderr));
}

#[tokio::test]
async fn an_owner_lists_a_machines_worktrees_with_the_terminals_there_and_removes_one_with_its_branch() {
    let studio = Machine::new();
    let api = studio.home.join("src/api");
    let links = studio.home.join("src/api-links");
    std::fs::create_dir_all(&api).unwrap();
    git(&api, &["init", "-q"]);
    std::fs::write(api.join("README.md"), "one\n").unwrap();
    git(&api, &["add", "-A"]);
    git(&api, &["commit", "-q", "-m", "first"]);
    git(&api, &["worktree", "add", "-q", "-b", "feat/links", links.to_str().unwrap()]);

    let bob = studio.connect("bob").await;
    assert!(bob.can(Feature::Worktrees));
    let what = StartTerminal {
        session: None,
        folder: Some(links.clone()),
        command: Some(vec!["/bin/cat".into()]),
        size: Size { cols: 80, rows: 24 },
        keep: Some(false),
        conversation: None,
    };
    let started = within("starting a terminal", bob.start(what)).await.unwrap();

    // At once, before the daemon has measured anything; then the same
    // list by itself, with the size.
    let answer = within("listing the worktrees", bob.worktrees()).await.unwrap();
    let unmeasured = answer.list;
    let size_of = |list: &Worktrees| list.repositories[0].worktrees[0].size;
    assert!(unmeasured.is_measuring() && size_of(&unmeasured) == DiskSize::Measuring, "{unmeasured:?}");
    let listed = within("its sizes", answer.measured.list()).await.expect("the list never came again");
    assert!(!listed.is_measuring() && size_of(&listed).bytes().is_some() && listed.is_again(&unmeasured), "{listed:?}");
    assert!(listed.searched_at > 0 && !listed.cut);
    let [repository] = &listed.repositories[..] else { panic!("{listed:?}") };
    let home = studio.home.canonicalize().unwrap();
    assert_eq!((&repository.path, repository.default_branch.as_deref()), (&home.join("src/api"), Some("main")));
    assert!(!repository.bare);
    // Only what can be cleaned up: never the main checkout.
    let [linked] = &repository.worktrees[..] else { panic!("{repository:?}") };
    assert_eq!((&linked.path, &linked.head), (&home.join("src/api-links"), &Head::Branch("feat/links".into())));
    let level = AgainstDefault { ahead: 0, behind: 0, files_changed: 0, insertions: 0, deletions: 0 };
    let Some(Facts { compared_with, uncommitted, last_commit_at }) = linked.facts() else {
        panic!("it wasn't read: {linked:?}")
    };
    // Compared with `main` at the commit both are on.
    let ComparedWith::MergeBase { branch, commit, counts } = compared_with else { panic!("{compared_with:?}") };
    assert_eq!((branch.as_str(), commit.len(), *counts), ("main", 40, level));
    assert_eq!((*uncommitted, last_commit_at.is_some()), (0, true));
    // Ages are against the daemon's clock, which is after the commit's.
    assert!(listed.age(last_commit_at.unwrap()) < Duration::from_secs(3600) && listed.age(u64::MAX).is_zero());
    assert!(linked.has_nothing_to_lose() && !linked.gone && !linked.locked);
    assert_eq!(linked.terminals, std::slice::from_ref(&started.terminal));

    // The main checkout is refused in the daemon's words; the linked one
    // goes, with its merged branch.
    let refused = within("removing the main checkout", bob.remove_worktree(&repository.path, Removal::default())).await;
    assert!(matches!(&refused, Err(Error::Refused(why)) if why.contains("main checkout")), "{refused:?}");
    let removal = Removal { force: false, delete_branch: true };
    let removed = within("removing the worktree", bob.remove_worktree(&linked.path, removal)).await.unwrap();
    assert_eq!(removed.branch, BranchOutcome::Deleted { branch: "feat/links".into() });
    assert!(!links.exists());
    // Its repository has no linked worktree left: it isn't listed, and
    // nothing lacks a size, so no second list is coming.
    let answer = within("listing again", bob.worktrees()).await.unwrap();
    let after = answer.list;
    assert!(after.repositories.is_empty() && !after.is_measuring() && !after.is_again(&listed), "{after:?}");
    assert_eq!(within("no second list", answer.measured.list()).await, None);
    // The list read before the removal is known not to show it; the one after, to.
    assert!(after.is_after(&removed) && !listed.is_after(&removed));
    // The terminal that worked there carries on.
    let sessions = bob.sessions().await.unwrap().now();
    assert!(sessions.iter().flat_map(|s| &s.terminals).any(|t| t.id == started.terminal));
}

/// The daemon's list, its first worktree of `size`.
fn listed(id: u64, size: Option<u64>) -> proto::ServerMsg {
    let worktree = proto::Worktree {
        path: "/src/api-links".into(),
        main: false,
        head: proto::Head::Detached("3f2a9c1".into()),
        locked: true,
        gone: false,
        made_at: Some(5),
        state: proto::WorktreeState::Read(proto::WorktreeFacts {
            last_commit_at: Some(6),
            compared_with: proto::ComparedWith::MergeBase {
                branch: "main".into(),
                commit: "9c1e5d2".into(),
                counts: proto::AgainstDefault { ahead: 0, behind: 3, files_changed: 0, insertions: 0, deletions: 0 },
            },
            uncommitted: 0,
        }),
        terminals: vec![0x1f],
        size,
    };
    // One git couldn't read, in a bare repository.
    let unreadable = proto::Worktree {
        path: "/src/api-broken".into(),
        state: proto::WorktreeState::Unreadable { reason: "index file corrupt".into() },
        terminals: vec![],
        size: Some(104_000_000),
        ..worktree.clone()
    };
    let repository = proto::Repository {
        path: "/src/api.git".into(),
        bare: true,
        default_branch: Some("main".into()),
        worktrees: vec![worktree, unreadable],
    };
    proto::ServerMsg::WorktreeList {
        id,
        searched_at: 9,
        cut: true,
        now: 10,
        generation: 7,
        repositories: vec![repository],
    }
}

#[tokio::test]
async fn a_daemon_a_test_plays_answers_both_requests_and_one_before_the_worktrees_is_never_asked() {
    let (client, mut daemon) = fake::client(proto::PROTOCOL_VERSION, 1).await.unwrap();
    let play = async {
        let (0, proto::ClientMsg::Worktrees { id }) = daemon.next().await else { panic!("not asked to list") };
        // Its first worktree isn't measured yet; then, with nothing
        // asked, the same list under the same id with its size.
        daemon.send(0, &listed(id, None)).await;
        daemon.send(0, &listed(id, Some(19_200_000_000))).await;
        let (0, proto::ClientMsg::Worktrees { id }) = daemon.next().await else { panic!("not asked to list again") };
        daemon.send(0, &listed(id, Some(19_200_000_000))).await;
        // One it can't measure: the second answer still has no size.
        let (0, proto::ClientMsg::Worktrees { id }) = daemon.next().await else { panic!("not asked a third time") };
        daemon.send(0, &listed(id, None)).await;
        daemon.send(0, &listed(id, None)).await;
        let (0, proto::ClientMsg::RemoveWorktree { id, path, force, delete_branch }) = daemon.next().await else {
            panic!("not asked to remove")
        };
        assert_eq!((path.as_str(), force, delete_branch), ("/src/api-links", true, true));
        let kept = proto::BranchOutcome::Kept { branch: "feat/links".into(), reason: "not fully merged".into() };
        daemon.send(0, &proto::ServerMsg::WorktreeRemoved { id, branch: kept, generation: 8 }).await;
    };
    let size_of = |list: &Worktrees| list.repositories[0].worktrees.iter().map(|w| w.size).collect::<Vec<_>>();
    let ask = async {
        let first = client.worktrees().await.unwrap();
        let measured = first.measured.list().await.expect("the list never came again");
        // A list that lacks no size is the only one: none is waited for.
        let again = client.worktrees().await.unwrap();
        assert_eq!((again.list.clone(), again.measured.list().await), (measured.clone(), None));
        // Measuring in the first answer; unknown for good once the second
        // still has none: nothing more is waited for.
        let unmeasurable = client.worktrees().await.unwrap();
        let last = unmeasurable.measured.list().await.expect("the list never came again");
        assert_eq!(size_of(&unmeasurable.list)[0], DiskSize::Measuring);
        assert_eq!(size_of(&last), [DiskSize::Unknown, DiskSize::Known(104_000_000)]);
        assert!(unmeasurable.list.is_measuring() && !last.is_measuring());
        let removal = Removal { force: true, delete_branch: true };
        (first.list, measured, client.remove_worktree("/src/api-links", removal).await.unwrap())
    };
    let ((listed, measured, removed), ()) = within("every request", async { tokio::join!(ask, play) }).await;
    assert!(listed.is_measuring() && !measured.is_measuring());
    assert_eq!(size_of(&listed), [DiskSize::Measuring, DiskSize::Known(104_000_000)]);
    assert_eq!(size_of(&measured), [DiskSize::Known(19_200_000_000), DiskSize::Known(104_000_000)]);
    let branch = removed.branch.clone();
    assert_eq!((listed.searched_at, listed.cut, listed.now), (9, true, 10));
    // Generation 7 was read before removal 8; the same or a later one would be after.
    assert!(!listed.is_after(&removed));
    let later = |generation| Worktrees { generation: Generation::new(generation), ..listed.clone() };
    assert!(!later(8).is_after(&removed) && later(9).is_after(&removed));
    assert_eq!((listed.age(6), listed.age(11)), (Duration::from_millis(4), Duration::ZERO));
    let compared = &listed.repositories[0].worktrees[0].facts().unwrap().compared_with;
    assert!(
        matches!(compared, ComparedWith::MergeBase { branch, commit, .. } if branch == "main" && commit == "9c1e5d2")
    );
    let worktree = &listed.repositories[0].worktrees[0];
    assert_eq!(worktree.terminals, [TerminalId::new(proto::id_address(0x1f))]);
    assert!(listed.repositories[0].bare && worktree.locked);
    assert!(worktree.has_nothing_to_lose(), "nothing uncommitted and no commit main lacks");
    // One that couldn't be read is told so, and is never said to have nothing to lose.
    let unreadable = &listed.repositories[0].worktrees[1];
    assert_eq!(unreadable.state, State::Unreadable { reason: "index file corrupt".into() });
    assert!(unreadable.facts().is_none() && !unreadable.has_nothing_to_lose());
    assert_eq!(branch, BranchOutcome::Kept { branch: "feat/links".into(), reason: "not fully merged".into() });

    // A path the protocol can't carry is never sent, and never reads as
    // the daemon's refusal: nothing offers to force it.
    use std::os::unix::ffi::OsStrExt as _;
    let not_utf8 = std::path::Path::new(std::ffi::OsStr::from_bytes(b"/w/\xff"));
    let unsent = within("a path that isn't UTF-8", client.remove_worktree(not_utf8, Removal::default())).await;
    assert!(matches!(&unsent, Err(Error::NotAnswered(why)) if why.contains("isn't valid UTF-8")), "{unsent:?}");

    // A daemon of the version released before the sizes lists main
    // checkouts and no sizes, and says no "worktree-sizes": refused here,
    // in words, and nothing is sent to it.
    let (client, mut older) = fake::client(proto::WORKTREES_SINCE, 1).await.unwrap();
    assert!(client.can(Feature::Release) && !client.can(Feature::Worktrees));
    let list = within("an older daemon's worktrees", client.worktrees()).await;
    assert!(matches!(&list, Err(Error::NotAnswered(why)) if why.contains("too old to list worktrees")), "{list:?}");
    let remove = within("removing on an older daemon", client.remove_worktree("/w", Removal::default())).await;
    assert!(matches!(&remove, Err(Error::NotAnswered(why)) if why.contains("too old")), "{remove:?}");
    let asked = tokio::time::timeout(Duration::from_millis(200), older.next()).await;
    assert!(asked.is_err(), "the older daemon was asked {asked:?}");
}
