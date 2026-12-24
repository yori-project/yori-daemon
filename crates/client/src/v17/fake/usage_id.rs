//! The usage ID and the system, asked of a daemon the test plays in major 1:
//! only one that lists `usage-id` is asked.

use super::major_one::{OneDaemon, Welcomed, establishing_welcomed};
use super::*;
use crate::UsageFacts;
use proto::{System, UsageId, capability, m1};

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

/// What `asked` of the client comes to when the daemon answers `facts`.
async fn answered<T: Send + 'static>(
    d: &mut OneDaemon,
    facts: UsageFacts,
    asked: impl Future<Output = Result<T, Error>> + Send + 'static,
) -> T {
    let asking = tokio::spawn(asked);
    let (0, ClientMsg::UsageId { id }) = d.next().await else { panic!("something else was asked") };
    d.send(0, &ServerMsg::UsageId { id, usage_id: facts.usage_id, system: facts.system }).await;
    asking.await.unwrap().unwrap()
}

#[tokio::test]
async fn the_usage_id_and_the_system_are_what_the_daemon_answers() {
    let (core, mut d) = connected(true).await;
    for usage_id in [Some(UsageId([7; UsageId::BYTES])), None] {
        for system in [Some(System::Windows), None] {
            let facts = UsageFacts { usage_id, system };
            let asked = core.clone();
            assert_eq!(answered(&mut d, facts, async move { asked.usage_facts().await }).await, facts);
            let asked = core.clone();
            assert_eq!(answered(&mut d, facts, async move { asked.usage_id().await }).await, usage_id);
        }
    }
}

/// Nobody answers here, so an ask sent would wait for ever.
#[tokio::test]
async fn a_daemon_that_cant_say_one_is_asked_nothing() {
    let (core, _d) = connected(false).await;
    let told =
        tokio::time::timeout(Duration::from_secs(10), async { (core.usage_facts().await, core.usage_id().await) });
    let (facts, usage_id) = told.await.expect("it was asked");
    assert_eq!(facts.unwrap(), UsageFacts { usage_id: None, system: None });
    assert_eq!(usage_id.unwrap(), None);
}
