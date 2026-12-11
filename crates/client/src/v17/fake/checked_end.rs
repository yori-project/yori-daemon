//! A checked end answers `Ended` only once the list says the program
//! ended, as a plain end does: so a `Remove` right after finds it ended.

use super::major_one::{Welcomed, establishing_welcomed};
use super::{running_terminal, session_with};
use crate::CheckedEnd;
use crate::fake::in_major_one;
use std::time::Duration;
use yori_proto::{self as proto, Change, ClientMsg, Made, ServerMsg, m1};

#[tokio::test]
async fn a_checked_end_answers_ended_only_once_the_list_says_it_ended() {
    let listed = |id| {
        let sessions = vec![session_with(vec![running_terminal(1, 1)])];
        m1::encode_server(0, &ServerMsg::Snapshot { id: Some(id), epoch: 1, seq: 0, sessions, pins: None }).unwrap()
    };
    let capabilities = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let build = proto::Build { release: in_major_one::RELEASE.into(), build: "played".into(), made: Made::Unsaid };
    let welcomed = Welcomed { transport: super::LOCAL, capabilities, build };
    let (core, established, mut d) = establishing_welcomed(welcomed, listed).await;
    established.unwrap();
    let ending = {
        let core = core.clone();
        tokio::spawn(async move { core.end_checked("api/1", &[]).await })
    };
    let (0, ClientMsg::EndChecked { id, .. }) = d.next().await else { panic!("no checked end") };
    d.send(0, &ServerMsg::Done { id }).await;
    // A change after the answer, once listed, says the answer was read.
    let mut titled = running_terminal(1, 1);
    titled.title = Some("after the answer".into());
    d.send(0, &ServerMsg::Event { seq: 1, change: Change::Terminal { session: 7, terminal: titled.clone() } }).await;
    let mut list = core.subscribe();
    let read =
        list.wait_for(|s| s.iter().flat_map(|s| &s.terminals).any(|t| t.title.as_deref() == Some("after the answer")));
    tokio::time::timeout(Duration::from_secs(10), read).await.expect("the change never listed").unwrap();
    let mut ending = ending;
    let early = tokio::time::timeout(Duration::from_millis(200), &mut ending).await;
    assert!(early.is_err(), "answered while the list says it runs: {early:?}");
    let exited =
        proto::TerminalInfo { state: proto::TerminalState::Exited { code: Some(129), ended_by: None }, ..titled };
    d.send(0, &ServerMsg::Event { seq: 2, change: Change::Terminal { session: 7, terminal: exited } }).await;
    let ended = tokio::time::timeout(Duration::from_secs(10), ending).await.expect("never answered");
    assert_eq!(ended.unwrap().unwrap(), CheckedEnd::Ended);
}
