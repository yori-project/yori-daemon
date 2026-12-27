//! Forwards and ports against a daemon the test plays in major 1: each
//! request goes out as the daemon reads it and its answer comes back as
//! this crate's types, a refusal in the daemon's words; the forwards it
//! tells are kept as told, a list told again unchanged being no news, and
//! only while the connection that told them is the client's; and a
//! terminal's ports come with its listing and change with its event.

use super::major_one::{OneDaemon, connected_in_major_one, establishing_on, welcomed_as_an_owner};
use super::*;
use crate::forwards::{Forward, Forwarded};
use proto::forwards::{ForwardAsk, ForwardInfo, ForwardTold};
use proto::{Change, Port, SessionInfo, TerminalInfo};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// The studio's key, as its forwards carry it.
const STUDIO: [u8; 32] = [7; 32];

const WAIT: Duration = Duration::from_secs(10);

/// The studio's port 3000, listening here at `local`.
fn studio_3000(local: u16) -> ForwardInfo {
    ForwardInfo { machine: "studio".into(), key: STUDIO, port: 3000, local, listening: true }
}

/// [`studio_3000`] as this crate gives it.
fn as_given(local: u16) -> Forward {
    let fingerprint = crate::Fingerprint(yori_net::key::fingerprint(&STUDIO).0);
    Forward { machine: "studio".into(), fingerprint, port: 3000, local, listening: true }
}

/// The request the client sent, on channel 0.
async fn asked(d: &mut OneDaemon) -> ForwardAsk {
    match d.next().await {
        (0, ClientMsg::Forwarding(ask)) => ask,
        other => panic!("not a forward's request: {other:?}"),
    }
}

#[tokio::test]
async fn a_forward_asked_goes_out_whole_and_comes_back_as_the_daemon_answered_it() {
    let (core, mut d) = connected_in_major_one().await;
    let asking = tokio::spawn({
        let core = core.clone();
        async move { core.forward("studio".into(), 3000, Some(8080)).await }
    });
    let ForwardAsk::Forward { id, machine, port, local } = asked(&mut d).await else { panic!("not a forward") };
    assert_eq!((machine.as_str(), port, local), ("studio", 3000, Some(8080)));
    let elsewhere = Some("port 3000 is taken here: in use".to_string());
    let answer = ForwardTold::Forwarded { id, forward: studio_3000(8080), elsewhere: elsewhere.clone() };
    d.send(0, &ServerMsg::Forwarding(answer)).await;
    let forwarded = tokio::time::timeout(WAIT, asking).await.unwrap().unwrap();
    assert_eq!(forwarded, Ok(Forwarded { forward: as_given(8080), elsewhere }));
}

#[tokio::test]
async fn a_forward_refused_is_refused_in_the_daemons_words() {
    let (core, mut d) = connected_in_major_one().await;
    let asking = tokio::spawn({
        let core = core.clone();
        async move { core.forward("studio".into(), 3000, None).await }
    });
    let id = asked(&mut d).await.id();
    let message = "nothing listens on studio:3000".to_string();
    d.send(0, &ServerMsg::Error { id: Some(id), message: message.clone() }).await;
    let refused = tokio::time::timeout(WAIT, asking).await.unwrap().unwrap();
    assert_eq!(refused, Err(Error::Refused(message)));
}

#[tokio::test]
async fn stopping_and_listing_forwards_ask_the_daemon_and_give_its_answers() {
    let (core, mut d) = connected_in_major_one().await;
    let stopping = tokio::spawn({
        let core = core.clone();
        async move { core.stop_forward("studio".into(), 3000).await }
    });
    let ForwardAsk::StopForward { id, machine, port } = asked(&mut d).await else { panic!("not a stop") };
    assert_eq!((machine.as_str(), port), ("studio", 3000));
    d.send(0, &ServerMsg::Done { id }).await;
    assert_eq!(tokio::time::timeout(WAIT, stopping).await.unwrap().unwrap(), Ok(()));

    let listing = tokio::spawn({
        let core = core.clone();
        async move { core.forwards().await }
    });
    let ForwardAsk::Forwards { id } = asked(&mut d).await else { panic!("not a list") };
    let answer = ForwardTold::Forwards { id, forwards: vec![studio_3000(3000)] };
    d.send(0, &ServerMsg::Forwarding(answer)).await;
    assert_eq!(tokio::time::timeout(WAIT, listing).await.unwrap().unwrap(), Ok(vec![as_given(3000)]));
}

#[tokio::test]
async fn the_forwards_told_are_kept_as_told_and_the_same_list_again_is_no_news() {
    let (core, mut d) = connected_in_major_one().await;
    let mut told = core.forwards_told();
    assert_eq!(*told.borrow_and_update(), None, "before the daemon tells them");
    let tell = |forwards| ServerMsg::Forwarding(ForwardTold::Changed { forwards });
    d.send(0, &tell(vec![studio_3000(3000)])).await;
    tokio::time::timeout(WAIT, told.changed()).await.unwrap().unwrap();
    assert_eq!(*told.borrow_and_update(), Some(vec![as_given(3000)]));
    // The same again, then none: the next news is that none is held.
    d.send(0, &tell(vec![studio_3000(3000)])).await;
    d.send(0, &tell(Vec::new())).await;
    tokio::time::timeout(WAIT, told.changed()).await.unwrap().unwrap();
    assert_eq!(*told.borrow_and_update(), Some(Vec::new()));
}

/// The answer to subscription `id`: no sessions.
fn empty(id: u64) -> ServerMsg {
    ServerMsg::Snapshot { id: Some(id), epoch: 1, seq: 0, sessions: Vec::new(), pins: None }
}

/// The forwards a daemon tells by itself: `forwards`.
fn changed(forwards: Vec<ForwardInfo>) -> ServerMsg {
    ServerMsg::Forwarding(ForwardTold::Changed { forwards })
}

/// The forwards as told, once they change from what `told` saw.
async fn next_told(told: &mut tokio::sync::watch::Receiver<Option<Vec<Forward>>>) -> Option<Vec<Forward>> {
    tokio::time::timeout(WAIT, told.changed()).await.expect("nothing told").expect("shut down");
    told.borrow_and_update().clone()
}

#[tokio::test]
async fn a_daemon_gone_leaves_no_forwards_told_and_one_answering_again_tells_its_own() {
    let (core, mut d) = connected_in_major_one().await;
    let mut told = core.forwards_told();
    d.send(0, &changed(vec![studio_3000(3000)])).await;
    assert_eq!(next_told(&mut told).await, Some(vec![as_given(3000)]));
    // Its forwards end with it (the gate's Q8): none is told while no
    // daemon answers.
    drop(d);
    assert_eq!(next_told(&mut told).await, None, "not told once the connection is lost");
    let telling = |mut d: OneDaemon, id| async move {
        d.send(0, &changed(vec![studio_3000(8080)])).await;
        d.send(0, &empty(id)).await;
        d
    };
    let (established, _d) = establishing_on(&core, welcomed_as_an_owner(), telling).await;
    established.unwrap();
    assert_eq!(*told.borrow(), Some(vec![as_given(8080)]), "what the daemon answering now told");
}

/// What a connection tells is the client's once that connection is: a
/// fresh one tells its list before it is installed, and the old one is
/// lost meanwhile, which clears what the old one told, never the fresh
/// one's.
#[tokio::test]
async fn a_fresh_connection_beside_a_lost_one_keeps_the_forwards_it_told_before_it_was_installed() {
    let (core, mut old) = connected_in_major_one().await;
    let mut told = core.forwards_told();
    old.send(0, &changed(Vec::new())).await;
    assert_eq!(next_told(&mut told).await, Some(Vec::new()));
    let mut connection = core.link.subscribe();
    let mut latest = core.news.latest_release.subscribe();
    let telling_then_lost = |mut d: OneDaemon, id| async move {
        d.send(0, &changed(vec![studio_3000(3000)])).await;
        // Read after the telling, so once it is kept the telling was read:
        // a release is kept whichever connection tells it.
        d.send(0, &ServerMsg::Release { latest: Some("0.1.9".into()) }).await;
        latest.wait_for(|l| l.is_some()).await.unwrap();
        drop(old);
        connection.wait_for(|l| l.is_none()).await.unwrap();
        d.send(0, &empty(id)).await;
        d
    };
    let (established, _new) = establishing_on(&core, welcomed_as_an_owner(), telling_then_lost).await;
    established.unwrap();
    assert_eq!(*core.forwards_told().borrow(), Some(vec![as_given(3000)]), "what the new connection told");
}

#[tokio::test]
async fn a_terminals_ports_come_with_its_listing_and_change_with_its_event() {
    let (core, mut d) = connected_in_major_one().await;
    let mut sessions = core.sessions.subscribe();
    let web = Port::at(3000, IpAddr::V4(Ipv4Addr::LOCALHOST));
    let terminal = TerminalInfo {
        id: 5,
        number: 1,
        name: None,
        command: "server".into(),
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
        ports: vec![web.clone()],
        mic_ready: false,
    };
    let session = SessionInfo {
        id: 7,
        name: "api".into(),
        members: vec![],
        terminals: vec![terminal],
        structure: proto::Structure::default(),
        role: Some(proto::Role::Owner),
        shared: false,
    };
    let ports = |s: &Vec<crate::Session>| s.first().and_then(|s| s.terminals.first()).map(|t| t.ports.clone());
    d.send(0, &ServerMsg::Event { seq: 1, change: Change::SessionAdded(session) }).await;
    let listed = tokio::time::timeout(WAIT, sessions.wait_for(|s| ports(s).is_some())).await.unwrap().unwrap();
    assert_eq!(ports(&listed), Some(vec![web.clone()]));
    drop(listed);
    let api = Port::at(8080, IpAddr::V6(Ipv6Addr::UNSPECIFIED));
    d.send(
        0,
        &ServerMsg::Event {
            seq: 2,
            change: Change::Ports { session: 7, terminal: 5, ports: vec![web.clone(), api.clone()] },
        },
    )
    .await;
    let changed = tokio::time::timeout(WAIT, sessions.wait_for(|s| ports(s).is_some_and(|p| p.len() == 2)));
    assert_eq!(ports(&changed.await.unwrap().unwrap()), Some(vec![web, api]));
}
