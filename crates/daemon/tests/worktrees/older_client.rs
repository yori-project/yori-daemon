//! A client of the version released before the worktrees: nothing of
//! them is ever sent to it, whatever it asks.

use super::harness::{Conn, Scratch, daemon, isolated};
use yori_daemon::Grant;
use yori_proto::{ClientMsg, RELEASE_SINCE, ServerMsg};

#[test]
fn a_client_of_the_released_version_before_is_never_sent_a_worktree_answer() {
    isolated(async {
        let scratch = Scratch::new();
        scratch.repository("api");
        scratch.worktree("api", "api-fix", "fix");
        let d = daemon(&scratch).await;
        let mut older = Conn::connect_speaking(&d, Grant::Machine, RELEASE_SINCE).await;

        // It asks for both all the same: the daemon answers each request
        // in turn, so both answers were made before the snapshot's.
        older.send(|id| ClientMsg::Worktrees { id }).await;
        let path = scratch.at("api-fix");
        older.send(|id| ClientMsg::RemoveWorktree { id, path, force: false, delete_branch: false }).await;
        let subscribed = older.send(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
        let heard = older.heard_until_answer(subscribed).await;

        let of_worktrees =
            |msg: &&ServerMsg| matches!(msg, ServerMsg::WorktreeList { .. } | ServerMsg::WorktreeRemoved { .. });
        assert_eq!(heard.iter().find(of_worktrees), None, "sent to a client of version {RELEASE_SINCE}");
        assert!(matches!(heard.last(), Some(ServerMsg::Snapshot { .. })), "{heard:?}");
        // The removal it couldn't hear the answer to was made: the answer
        // was kept back, not the request refused.
        assert!(!scratch.home().join("api-fix").exists());
    });
}
