//! A folder deleted with everything in it holds up nothing else: it is
//! begun and answered as it ends, waiting its turn if many are, and not
//! begun for a connection hung up on meanwhile.

use super::*;
use crate::grant::MadeFrom;
use crate::worktrees::scratch::Scratch;
use crate::{Grant, Peer};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;
use tokio::sync::{mpsc, watch};

/// An owner's connection, and what it is sent.
fn owner() -> (Conn, mpsc::Receiver<(u16, ServerMsg)>) {
    let (out, told) = mpsc::channel(64);
    let conn = Conn {
        checked_paste: Arc::default(),
        id: 1,
        changing_keys: Arc::default(),
        name: "a test's".into(),
        capabilities: Arc::new([]),
        grant: Grant::Machine,
        peer: Peer::ThisMachine,
        out,
        channels: Arc::default(),
        handed_over: Arc::new(AtomicU64::new(0)),
        subscription: Arc::default(),
        hangup: Arc::new(watch::channel(None).0),
        flushes: Arc::default(),
        looking: Arc::default(),
        caller: MadeFrom::Outside,
    };
    (conn, told)
}

/// A folder with a file in it, in `scratch`: its path.
fn full_folder(scratch: &Scratch) -> std::path::PathBuf {
    let folder = scratch.path().join("full");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("file"), b"").unwrap();
    folder
}

#[tokio::test]
async fn a_tree_is_deleted_behind_the_connections_other_requests_and_answered_as_it_ends() {
    let (daemon, scratch) = (Daemon::new(), Scratch::new());
    let folder = full_folder(&scratch);
    let (conn, mut told) = owner();
    let every_turn = daemon.tree_deletes.acquire_many(u32::try_from(TREES_DELETED_AT_ONCE).unwrap()).await.unwrap();
    daemon.delete_tree(&conn, 7, folder.display().to_string()).unwrap();
    // The connection's next request is served, the delete still waiting.
    let made = scratch.path().join("made").display().to_string();
    daemon.create_file(&conn, 8, made).await.unwrap();
    assert!(folder.exists() && told.try_recv().is_err(), "begun before its turn");
    drop(every_turn);
    let answer = tokio::time::timeout(Duration::from_secs(30), told.recv()).await.expect("never answered");
    assert_eq!(answer, Some((0, ServerMsg::Done { id: 7 })));
    assert!(!folder.exists());
}

#[tokio::test]
async fn a_tree_whose_connection_was_hung_up_on_before_its_turn_is_left() {
    let (daemon, scratch) = (Daemon::new(), Scratch::new());
    let folder = full_folder(&scratch);
    let (conn, mut told) = owner();
    let every_turn = daemon.tree_deletes.acquire_many(u32::try_from(TREES_DELETED_AT_ONCE).unwrap()).await.unwrap();
    daemon.delete_tree(&conn, 7, folder.display().to_string()).unwrap();
    conn.hangup.send_replace(Some(crate::served::Hangup::CutOff("removed".into())));
    drop((conn, every_turn));
    let ended = tokio::time::timeout(Duration::from_secs(30), told.recv()).await.expect("still waiting");
    assert_eq!(ended, None, "nothing is answered");
    assert!(folder.join("file").exists());
}
