//! A connection ended while its key is let in still (#231): each chat
//! watch about to say why it ended (its session taken) says so, and the
//! rest, of sessions it keeps, are closed.

use super::conn;
use crate::{Channel, Credit, Lane, TaskGuard};
use std::time::Duration;
use yori_proto::{ChatEnd, ServerMsg};

#[tokio::test]
async fn a_watch_whose_role_went_says_so_and_a_watch_of_a_session_kept_is_closed() {
    let (conn, mut told) = conn();
    let out = conn.out.clone();
    let taken = TaskGuard::spawn(async move {
        tokio::task::yield_now().await;
        out.send((1, ServerMsg::ChatEnded(ChatEnd::NoRole))).await.unwrap();
    });
    let kept = TaskGuard::spawn(std::future::pending());
    for (n, task) in [(1, taken), (2, kept)] {
        let open = Channel { lane: Lane::Chat, credit: Credit::new(), _task: Some(task) };
        conn.channels.lock().unwrap().insert(n, open);
    }
    conn.close_chat_watches(Duration::from_millis(300)).await;
    let mut said = Vec::new();
    while let Ok(msg) = told.try_recv() {
        said.push(msg);
    }
    assert_eq!(said, [(1, ServerMsg::ChatEnded(ChatEnd::NoRole)), (2, ServerMsg::Closed)]);
    assert!(!conn.channels.lock().unwrap().contains_key(&2), "the closed one's number is free again");
}
