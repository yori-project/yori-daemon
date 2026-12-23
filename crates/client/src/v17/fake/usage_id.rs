//! The usage ID, asked of a daemon the test plays in major 1: only one that
//! lists `usage-id` is asked.

use super::major_one::{OneDaemon, Welcomed, establishing_welcomed};
use super::*;
use proto::{UsageId, capability, m1};

/// A client greeted in major 1 by a daemon listing every registered
/// capability, `usage-id` among them only if `can`.
async fn connected(can: bool) -> (Arc<Core>, OneDaemon) {
    let listed = proto::CAPABILITIES.iter().filter(|c| can || **c != capability::USAGE_ID);
    let build = proto::Build { release: "0.1.28".into(), build: "played".into(), made: proto::Made::Unsaid };
    let welcomed = Welcomed { transport: LOCAL, capabilities: listed.map(|c| c.to_string()).collect(), build };
    let empty = |id| ServerMsg::Snapshot { id: Some(id), epoch: 1, seq: 0, sessions: Vec::new(), pins: None };
    let answer = |id| m1::encode_server(0, &empty(id)).expect("major 1 carries it");
    let (core, established, d) = establishing_welcomed(welcomed, answer).await;
    established.unwrap();
    (core, d)
}

#[tokio::test]
async fn the_usage_id_is_what_the_daemon_answers() {
    let (core, mut d) = connected(true).await;
    for told in [Some(UsageId([7; UsageId::BYTES])), None] {
        let asking = tokio::spawn({
            let core = core.clone();
            async move { core.usage_id().await }
        });
        let (0, ClientMsg::UsageId { id }) = d.next().await else { panic!("something else was asked") };
        d.send(0, &ServerMsg::UsageId { id, usage_id: told }).await;
        assert_eq!(asking.await.unwrap().unwrap(), told);
    }
}

/// Nobody answers here, so an ask sent would wait for ever.
#[tokio::test]
async fn a_daemon_that_cant_say_one_is_asked_nothing() {
    let (core, _d) = connected(false).await;
    let told = tokio::time::timeout(Duration::from_secs(10), core.usage_id()).await.expect("it was asked");
    assert_eq!(told.unwrap(), None);
}
