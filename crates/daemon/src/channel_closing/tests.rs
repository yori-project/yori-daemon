//! Closing a connection's channels: nothing of a channel after its
//! `Closed`, and a connection the daemon closes reads nothing more from
//! the moment it does, while its chat watches still say why they ended.

mod hang_up;
mod unflushed;

use crate::grant::MadeFrom;
use crate::{Channel, Conn, Credit, Grant, Lane, Peer, TaskGuard};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use yori_proto::{ChatEnd, ServerMsg};

const CHANNEL: u16 = 1;

fn conn() -> (Conn, mpsc::Receiver<(u16, ServerMsg)>) {
    let (out, told) = mpsc::channel(16);
    let conn = Conn {
        checked_paste: Arc::default(),
        id: 1,
        changing_keys: Arc::default(),
        name: "a test's".into(),
        capabilities: Arc::new([]),
        grant: Grant::sessions([]),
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_a_channels_task_queues_comes_after_the_closed_its_client_asked_for() {
    let (conn, mut told) = conn();
    let (started, has_started) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let out = conn.out.clone();
    // A task in the midst of telling as the close comes: running, not
    // waiting at an await, so being told to stop doesn't stop it yet.
    let task = TaskGuard::spawn(async move {
        started.send(()).unwrap();
        released.recv().unwrap();
        out.try_send((CHANNEL, ServerMsg::ChatEnded(ChatEnd::NoRole))).unwrap();
    });
    let open = Channel { lane: Lane::Chat, credit: Credit::new(), _task: Some(task) };
    conn.channels.lock().unwrap().insert(CHANNEL, open);
    has_started.recv().unwrap();
    let releasing = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        release.send(()).unwrap();
    });
    conn.close_as_asked(CHANNEL).await.unwrap();
    releasing.join().unwrap();
    let mut on_channel = Vec::new();
    while let Ok(Some((channel, msg))) = tokio::time::timeout(Duration::from_millis(200), told.recv()).await {
        assert_eq!(channel, CHANNEL);
        on_channel.push(msg);
    }
    assert_eq!(on_channel, [ServerMsg::ChatEnded(ChatEnd::NoRole), ServerMsg::Closed]);
    assert!(conn.channels.lock().unwrap().is_empty(), "its number is free once its Closed is queued");
}
