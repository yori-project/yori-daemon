//! When a list was read: against
//! the daemon's own clock, and before or after each removal, by the
//! generation both carry, across a daemon's restart too.

use super::harness::{Conn, Scratch, daemon, isolated};
use std::time::{SystemTime, UNIX_EPOCH};
use yori_daemon::Grant;
use yori_proto::ServerMsg;

fn clock() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
}

#[test]
fn a_list_says_the_daemons_clock_as_it_answered() {
    isolated(async {
        let scratch = Scratch::new();
        scratch.repository("api");
        let d = daemon(&scratch).await;
        let mut owner = Conn::before_sizes(&d, Grant::Machine).await;
        let before = clock();
        let listed = owner.worktrees().await;
        assert!((before..=clock()).contains(&listed.now), "{} isn't when it answered", listed.now);
        assert!(listed.now >= listed.searched_at);
    });
}

#[test]
fn a_list_is_after_a_removal_only_when_read_after_it_and_a_restarted_daemons_always_is() {
    isolated(async {
        let scratch = Scratch::new();
        scratch.repository("api");
        scratch.worktree("api", "api-fix", "fix");
        let d = daemon(&scratch).await;
        let mut owner = Conn::before_sizes(&d, Grant::Machine).await;

        let before = owner.worktrees().await;
        let ServerMsg::WorktreeRemoved { generation: removed, .. } =
            owner.remove(&scratch.at("api-fix"), false, false).await
        else {
            panic!("not removed")
        };
        let after = owner.worktrees().await;
        assert!(before.generation < removed, "a list read before the removal is said to be after it");
        assert!(after.generation > removed, "a list read after the removal isn't said to be");
        assert!(before.worktree(&scratch.at("api-fix")).is_some() && after.worktree(&scratch.at("api-fix")).is_none());

        // Another daemon for the same home, started later: its lists are
        // after everything the first one removed.
        drop((owner, d));
        let restarted = daemon(&scratch).await;
        let listed = Conn::before_sizes(&restarted, Grant::Machine).await.worktrees().await;
        assert!(listed.generation > removed && listed.generation > after.generation);
    });
}
