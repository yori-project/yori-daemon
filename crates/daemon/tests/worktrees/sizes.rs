//! What a client of protocol 35 is listed: only what
//! can be cleaned up, each worktree with its size on disk once the daemon
//! has measured it, told a second time with nothing asked again; and a
//! client of 34, released before, exactly what it always was.

use super::harness::{Conn, Listed, Scratch, daemon, isolated};
use std::os::unix::fs::PermissionsExt as _;
use yori_daemon::Grant;
use yori_proto::{ClientMsg, ServerMsg};

/// A home with a repository `api` and its linked worktrees `links` (over
/// 300 kB of build output) and `typo`, a repository `web` with no linked
/// worktree, and a bare repository with one.
fn home() -> Scratch {
    let scratch = Scratch::new();
    scratch.repository("api");
    scratch.worktree("api", "links", "feat/links");
    scratch.write("links/target/debug/app", &"x".repeat(300_000));
    scratch.worktree("api", "typo", "fix/typo");
    scratch.repository("web");
    scratch.repository("../seed");
    scratch.git("store", &["clone", "-q", "--bare", &scratch.at("../seed"), "api.git"]);
    scratch.git("store/api.git", &["worktree", "add", "-q", "-b", "fix", &scratch.at("store/fix")]);
    scratch
}

/// Each repository listed with its worktrees' folders, by path.
fn folders(listed: &Listed) -> Vec<(&str, Vec<&str>)> {
    fn worktrees(repository: &yori_proto::Repository) -> Vec<&str> {
        repository.worktrees.iter().map(|w| w.path.as_str()).collect()
    }
    listed.repositories.iter().map(|r| (r.path.as_str(), worktrees(r))).collect()
}

/// Every worktree's size, in the order listed.
fn sizes(listed: &Listed) -> Vec<Option<u64>> {
    listed.repositories.iter().flat_map(|r| &r.worktrees).map(|w| w.size).collect()
}

/// How many lists `conn` is sent before the answer to a request made now:
/// each request is answered in turn, so none made before it is still to
/// be answered.
async fn lists_before_the_next_answer(conn: &mut Conn) -> usize {
    let subscribed = conn.send(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
    let heard = conn.heard_until_answer(subscribed).await;
    heard.iter().filter(|msg| matches!(msg, ServerMsg::WorktreeList { .. })).count()
}

#[test]
fn a_client_of_35_is_listed_only_linked_worktrees_and_told_their_sizes_once_measured_with_nothing_asked_again() {
    isolated(async {
        let scratch = home();
        let d = daemon(&scratch).await;
        let mut owner = Conn::connect(&d, Grant::Machine).await;

        // At once, before anything is measured: no main checkout, no
        // repository without a linked worktree, and no size yet.
        let first = owner.worktrees().await;
        let (api, bare) = (scratch.at("api"), scratch.at("store/api.git"));
        let (links, typo, fix) = (scratch.at("links"), scratch.at("typo"), scratch.at("store/fix"));
        let cleanable = [(api.as_str(), vec![links.as_str(), typo.as_str()]), (bare.as_str(), vec![fix.as_str()])];
        assert_eq!(folders(&first), cleanable);
        assert!(first.repositories.iter().flat_map(|r| &r.worktrees).all(|w| !w.main), "{first:?}");
        assert_eq!(sizes(&first), [None, None, None]);

        // The same list again, under the same id, with every size.
        let second = Listed::from(owner.heard().await);
        assert_eq!((second.id, second.generation, folders(&second)), (first.id, first.generation, cleanable.to_vec()));
        let [links, typo, fix] = sizes(&second)[..] else { panic!("{second:?}") };
        assert!(links.unwrap() >= 300_000 && typo.unwrap() < links.unwrap() && fix.is_some(), "{second:?}");
        // Once: nothing more comes for that ask.
        assert_eq!(lists_before_the_next_answer(&mut owner).await, 0);

        // An ask that lacks no size is answered once, with them.
        let known = owner.worktrees().await;
        assert_eq!(sizes(&known), sizes(&second));
        assert_eq!(lists_before_the_next_answer(&mut owner).await, 0);
        // Kept for the next daemon, beside the repositories found.
        let kept = std::fs::read_to_string(scratch.home().join("../yori/state/worktree-sizes.json")).unwrap();
        assert!(kept.contains(&scratch.at("links")) && !kept.contains(&format!("\"{api}\":{{")), "{kept}");
    });
}

#[test]
fn a_client_of_34_is_still_listed_every_checkout_without_sizes_and_once() {
    isolated(async {
        let scratch = home();
        let d = daemon(&scratch).await;
        let mut released = Conn::before_sizes(&d, Grant::Machine).await;

        let listed = released.worktrees().await;
        let (api, web, bare) = (scratch.at("api"), scratch.at("web"), scratch.at("store/api.git"));
        let (links, typo, fix) = (scratch.at("links"), scratch.at("typo"), scratch.at("store/fix"));
        let every = [
            (api.as_str(), vec![api.as_str(), links.as_str(), typo.as_str()]),
            (bare.as_str(), vec![fix.as_str()]),
            (web.as_str(), vec![web.as_str()]),
        ];
        assert_eq!(folders(&listed), every);
        assert!(listed.repository(&api).worktrees[0].main);
        assert_eq!(sizes(&listed), [None; 5]);
        // One answer for each ask, whatever a newer client is told meanwhile.
        let mut newer = Conn::connect(&d, Grant::Machine).await;
        let first = newer.worktrees().await;
        assert_eq!(sizes(&Listed::from(newer.heard().await)).len(), sizes(&first).len());
        assert_eq!(lists_before_the_next_answer(&mut released).await, 0);
        // Asked again once everything is measured: as before, with no size.
        assert_eq!(sizes(&released.worktrees().await), [None; 5]);
    });
}

/// Ask for the worktrees and wait for whatever its answers are: the
/// list as it stands once nothing more is coming for the ask, and
/// whether it came twice.
async fn asked_to_the_end(conn: &mut Conn) -> (Listed, bool) {
    let first = conn.worktrees().await;
    if sizes(&first).iter().all(Option::is_some) {
        return (first, false);
    }
    let second = Listed::from(conn.heard().await);
    assert_eq!(second.id, first.id, "another ask's list");
    (second, true)
}

/// What the daemon keeps of the sizes for its next start.
fn kept(scratch: &Scratch) -> String {
    std::fs::read_to_string(scratch.home().join("../yori/state/worktree-sizes.json")).unwrap_or_default()
}

#[test]
fn the_second_answer_comes_once_whatever_is_measured_after_it() {
    isolated(async {
        let scratch = home();
        let d = daemon(&scratch).await;
        let mut owner = Conn::connect(&d, Grant::Machine).await;
        let (first, twice) = asked_to_the_end(&mut owner).await;
        assert!(twice && sizes(&first).iter().all(Option::is_some), "{first:?}");
        // More is measured for someone else's ask: a worktree made since.
        scratch.worktree("api", "later", "later");
        let mut other = Conn::connect(&d, Grant::Machine).await;
        let (after, twice) = asked_to_the_end(&mut other).await;
        assert!(twice && after.worktree(&scratch.at("later")).unwrap().size.is_some(), "{after:?}");
        // Nothing of it reaches the ask already answered twice.
        assert_eq!(lists_before_the_next_answer(&mut owner).await, 0);
    });
}

#[test]
fn an_asker_gone_before_its_second_answer_harms_nothing() {
    isolated(async {
        let scratch = home();
        let d = daemon(&scratch).await;
        let mut gone = Conn::connect(&d, Grant::Machine).await;
        gone.send(|id| ClientMsg::Worktrees { id }).await;
        drop(gone);
        // The daemon carries on: the next asker is told every size.
        let mut next = Conn::connect(&d, Grant::Machine).await;
        let (listed, _) = asked_to_the_end(&mut next).await;
        assert!(sizes(&listed).iter().all(Option::is_some), "{listed:?}");
        assert_eq!(lists_before_the_next_answer(&mut next).await, 0);
    });
}

#[test]
fn two_asks_at_once_are_each_answered_their_own_lists() {
    isolated(async {
        let scratch = home();
        let d = daemon(&scratch).await;
        let mut one = Conn::connect(&d, Grant::Machine).await;
        let mut two = Conn::connect(&d, Grant::Machine).await;
        let asked =
            [one.send(|id| ClientMsg::Worktrees { id }).await, two.send(|id| ClientMsg::Worktrees { id }).await];
        for (conn, id) in [&mut one, &mut two].into_iter().zip(asked) {
            let first = Listed::from(conn.heard_until_answer(id).await.pop().unwrap());
            let last = match sizes(&first).iter().all(Option::is_some) {
                true => first,
                false => Listed::from(conn.heard().await),
            };
            assert_eq!((last.id, sizes(&last).len()), (id, 3));
            assert!(sizes(&last).iter().all(Option::is_some), "{last:?}");
            assert_eq!(lists_before_the_next_answer(conn).await, 0);
        }
    });
}

#[test]
fn a_repository_left_out_of_one_answer_keeps_its_sizes() {
    isolated(async {
        let scratch = Scratch::new();
        scratch.repository("disk/api");
        scratch.worktree("disk/api", "disk/links", "feat/links");
        let d = daemon(&scratch).await;
        let mut owner = Conn::connect(&d, Grant::Machine).await;
        let (measured, _) = asked_to_the_end(&mut owner).await;
        // Its folder can't be entered for now: nothing of it is listed.
        let disk = scratch.home().join("disk");
        std::fs::set_permissions(&disk, std::fs::Permissions::from_mode(0o000)).unwrap();
        let hidden = owner.worktrees().await;
        std::fs::set_permissions(&disk, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(hidden.repositories.is_empty(), "{hidden:?}");
        // Listed again, its size is told at once: it was never forgotten.
        let back = owner.worktrees().await;
        assert_eq!((sizes(&back), sizes(&back)[0].is_some()), (sizes(&measured), true));
        assert!(kept(&scratch).contains(&scratch.at("disk/links")));
    });
}

#[test]
fn a_worktree_removed_is_forgotten_at_once_in_what_is_kept_too() {
    isolated(async {
        let scratch = home();
        let d = daemon(&scratch).await;
        let mut owner = Conn::connect(&d, Grant::Machine).await;
        asked_to_the_end(&mut owner).await;
        assert!(kept(&scratch).contains(&scratch.at("typo")));
        let removed = owner.remove(&scratch.at("typo"), false, false).await;
        assert!(matches!(removed, ServerMsg::WorktreeRemoved { .. }), "{removed:?}");
        let kept = kept(&scratch);
        assert!(!kept.contains(&scratch.at("typo")) && kept.contains(&scratch.at("links")), "{kept}");
    });
}

#[test]
fn a_worktree_made_again_where_one_was_is_measured_anew_by_the_next_daemon_too() {
    isolated(async {
        let scratch = home();
        let d = daemon(&scratch).await;
        let (measured, _) = asked_to_the_end(&mut Conn::connect(&d, Grant::Machine).await).await;
        let big = measured.worktree(&scratch.at("links")).unwrap().size.unwrap();
        drop(d);
        // Removed and made again at the same path while no daemon ran,
        // without its build output.
        scratch.git("api", &["worktree", "remove", "--force", &scratch.at("links")]);
        scratch.git("api", &["worktree", "add", "-q", "-b", "again", &scratch.at("links")]);

        let next = daemon(&scratch).await;
        let mut owner = Conn::connect(&next, Grant::Machine).await;
        let first = owner.worktrees().await;
        // Not the size kept of the one that was there: none yet, though
        // the others' are told at once from what was kept.
        let size_of = |listed: &Listed, name: &str| listed.worktree(&scratch.at(name)).unwrap().size;
        assert_eq!((size_of(&first, "links"), size_of(&first, "typo")), (None, size_of(&measured, "typo")));
        let second = Listed::from(owner.heard().await);
        let anew = size_of(&second, "links").unwrap();
        assert!(anew < 300_000 && anew < big, "{anew} after {big}");
    });
}
