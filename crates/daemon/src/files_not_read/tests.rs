//! Telling a connection the files not read: once at first, then only
//! when what would be told differs from what was told last.

use super::tell;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use yori_proto::{FileLeftAlone, FileSetAside, FilesNotRead, LeftAlone, ServerMsg};

/// Long enough for a telling queued at once to have come.
const SETTLE: Duration = Duration::from_millis(200);

fn none() -> FilesNotRead {
    FilesNotRead { left_alone: Vec::new(), set_aside: Vec::new() }
}

fn a_later_chat() -> FilesNotRead {
    let hot = FileLeftAlone { kind: "chat-relay-hot".into(), why: LeftAlone::Lacks(vec!["later".into()]) };
    FilesNotRead { left_alone: vec![hot], set_aside: Vec::new() }
}

fn a_damaged_chat() -> FilesNotRead {
    let aside = FileSetAside { kind: "chat-relay-hot".into(), copy: Some("/h/state/chat-relay/7.corrupt-1".into()) };
    FilesNotRead { left_alone: Vec::new(), set_aside: vec![aside] }
}

/// What `told` holds now, without waiting past [`SETTLE`].
async fn told_now(told: &mut mpsc::Receiver<(u16, ServerMsg)>) -> Vec<(u16, ServerMsg)> {
    let mut all = Vec::new();
    while let Ok(Some(msg)) = tokio::time::timeout(SETTLE, told.recv()).await {
        all.push(msg);
    }
    all
}

#[tokio::test]
async fn told_at_first_then_only_when_the_lists_differ_from_the_last_told() {
    let (out, mut told) = mpsc::channel(16);
    let (changed, changes) = watch::channel(0u64);
    let lists = Arc::new(Mutex::new(none()));
    let looked = lists.clone();
    let _telling = tell(out, changes, move || Some(looked.lock().unwrap().clone())).await.expect("told");
    assert_eq!(told_now(&mut told).await, [(0, ServerMsg::FilesNotRead(none()))], "at first, on channel 0");

    changed.send_modify(|n| *n += 1);
    assert_eq!(told_now(&mut told).await, [], "a change that changed nothing tells nothing");

    *lists.lock().unwrap() = a_later_chat();
    changed.send_modify(|n| *n += 1);
    assert_eq!(told_now(&mut told).await, [(0, ServerMsg::FilesNotRead(a_later_chat()))]);

    *lists.lock().unwrap() = a_damaged_chat();
    changed.send_modify(|n| *n += 1);
    assert_eq!(told_now(&mut told).await, [(0, ServerMsg::FilesNotRead(a_damaged_chat()))]);
}

#[tokio::test]
async fn a_change_made_while_the_first_is_told_is_told_after_it() {
    let (out, mut told) = mpsc::channel(16);
    let (changed, changes) = watch::channel(0u64);
    let lists = Arc::new(Mutex::new(none()));
    let looked = lists.clone();
    let now = move || {
        let seen = looked.lock().unwrap().clone();
        // Changed right after the first look, before anything waits.
        if seen == none() {
            *looked.lock().unwrap() = a_later_chat();
            changed.send_modify(|n| *n += 1);
        }
        Some(seen)
    };
    let _telling = tell(out, changes, now).await.expect("told");
    let all = told_now(&mut told).await;
    assert_eq!(all, [(0, ServerMsg::FilesNotRead(none())), (0, ServerMsg::FilesNotRead(a_later_chat()))]);
}

#[tokio::test]
async fn nothing_is_told_once_the_daemon_is_gone() {
    let (out, mut told) = mpsc::channel(16);
    let (_changed, changes) = watch::channel(0u64);
    assert!(tell(out, changes, || None).await.is_none());
    assert_eq!(told_now(&mut told).await, []);
}
