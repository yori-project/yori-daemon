//! A removal is told before the list that no longer has it: whoever reads
//! the news finds the terminal still listed, so who had ended it is known.

use super::connected;
use crate::Removal;
use std::time::Duration;
use yori_proto::{self as proto, Change, ServerMsg, SessionInfo, TerminalInfo};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removal_is_told_while_the_list_still_has_it() {
    let (core, mut d) = connected().await;
    let mut listing = core.subscribe();
    let added = Change::SessionAdded(session_with(vec![terminal(1, 1), terminal(2, 2)]));
    d.send(0, &ServerMsg::Event { seq: 1, change: added }).await;
    let listed = tokio::time::timeout(Duration::from_secs(10), listing.wait_for(|s| !s.is_empty())).await;
    drop(listed.expect("the session never listed").unwrap());
    let mut news = core.subscribe_removals();
    // Held, the list can't change: the news must come all the same.
    let list = core.sessions.borrow();
    let removed = Change::TerminalRemoved { session: 7, terminal: 1, by: None };
    d.send(0, &ServerMsg::Event { seq: 2, change: removed }).await;
    let told = tokio::time::timeout(Duration::from_secs(10), news.recv()).await;
    let told = told.expect("the news waited for the list to change").unwrap();
    assert!(list.iter().any(|s| s.terminals.len() == 2), "the list changed before the news was told");
    drop(list);
    assert!(matches!(told, Removal::Removed { .. }), "{told:?}");
}

fn session_with(terminals: Vec<TerminalInfo>) -> SessionInfo {
    SessionInfo {
        id: 7,
        name: "api".into(),
        members: Vec::new(),
        terminals,
        structure: Default::default(),
        role: Some(proto::Role::Owner),
        shared: false,
    }
}

fn terminal(id: u64, number: u32) -> TerminalInfo {
    TerminalInfo {
        id,
        number,
        name: None,
        command: "/bin/sh".into(),
        folder: None,
        title: None,
        cols: 80,
        rows: 24,
        state: proto::TerminalState::Running,
        approximate: false,
        cap_hit: false,
        keep: false,
        program: None,
        started_by: None,
        agent: None,
        parent: None,
        conversation: None,
    }
}
