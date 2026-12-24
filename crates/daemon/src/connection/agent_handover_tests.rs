use super::*;
use crate::link::{Link, Speaks};
use yori_proto::agent_handover::{Fingerprint, Refusal, ReviewedBrief};
use yori_proto::holder::{
    ToHolder,
    checked::{CheckedPaste, HandoverOrigin},
};

#[tokio::test]
async fn client_eof_cancels_checked_input_with_a_healthy_holder_link() {
    let daemon = Daemon::new();
    let (client, server) = tokio::io::duplex(65536);
    let (reader, writer) = tokio::io::split(server);
    let wire = Wire { rd: proto::reader(reader), wr: proto::writer(writer), speech: Speech::One };
    let greeted = Greeted {
        id: 77,
        name: "desk".into(),
        capabilities: vec![],
        grant: Grant::Machine,
        peer: Peer::ThisMachine,
        path: None,
        caller: MadeFrom::Outside,
    };
    let serving = tokio::spawn(daemon.clone().serve_as(wire, greeted, None));
    let (reader, mut writer) = tokio::io::split(client);
    let mut reader = proto::reader(reader);
    assert!(proto::recv_frame(&mut reader).await.unwrap().is_some());
    let conn = daemon.conns.lock().unwrap().get(&77).unwrap().clone();
    let (link, mut outbox) = Link::to_outbox(Speaks::One);
    let (flight, _answer) = conn.checked_paste.dispatch(&link, paste()).unwrap();
    assert!(matches!(outbox.recv().await, Some(ToHolder::CheckedPaste(_))));
    tokio::io::AsyncWriteExt::shutdown(&mut writer).await.unwrap();
    let cancelled = tokio::time::timeout(std::time::Duration::from_secs(2), outbox.recv()).await.unwrap();
    assert!(matches!(cancelled, Some(ToHolder::CancelCheckedPaste { request: 31, caller: 77 })));
    assert!(!link.is_cut(), "client EOF must not require holder loss");
    drop(flight);
    assert!(
        matches!(conn.checked_paste.dispatch(&link, paste()), Err(Refusal::InputUnavailable)),
        "already queued requests must not dispatch after EOF"
    );
    drop(conn);
    drop(reader);
    let served = tokio::time::timeout(std::time::Duration::from_secs(2), serving).await.unwrap().unwrap();
    assert!(served.ended.is_ok());
}

fn paste() -> CheckedPaste {
    CheckedPaste {
        request: 31,
        terminal: 1,
        origin: HandoverOrigin { caller: 77, source: Fingerprint::read(&[1; 32]).unwrap() },
        launch: Fingerprint::read(&[2; 32]).unwrap(),
        observed_output: 0,
        brief: ReviewedBrief::new("reviewed text".into()).unwrap(),
    }
}
