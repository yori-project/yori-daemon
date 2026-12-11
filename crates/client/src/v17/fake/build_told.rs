//! The build of a daemon of 0.1.1 the test plays, whose welcome says none:
//! an Owner's client asks its status once on each connection and keeps
//! the build it says while that connection is the client's; a member's
//! never asks, and never knows it.

use super::*;
use crate::fake::as_0_1_1;

#[tokio::test]
async fn an_owners_client_of_0_1_1_asks_its_status_once_and_keeps_its_build_but_no_files() {
    let (core, mut d) = connected().await;
    // Read here, not passed over, so a second ask is seen.
    d.answers_status = false;
    let (0, ClientMsg::Status { id }) = d.next().await else { panic!("its status wasn't asked") };
    d.send(0, &as_0_1_1::status(id)).await;
    assert_eq!(build_said(&core).await, Some(as_0_1_1::build()), "as its status says it, stamp and all");
    asks_nothing_more(&core, &mut d).await;
    assert_eq!(*core.said.files_not_read.borrow(), None, "0.1.1's status can't say them: not told, never none");
}

#[tokio::test]
async fn a_members_client_of_0_1_1_never_asks_and_never_knows_its_build() {
    let core = new_core();
    let member = Transport { owns_machine: false };
    let ((established, mut d), _) = dial_as(&core, Some(legacy_capabilities()), member).await;
    established.unwrap();
    asks_nothing_more(&core, &mut d).await;
    assert_eq!(*core.said.build.borrow(), None);
}

#[tokio::test]
async fn the_build_a_connection_to_0_1_1_said_goes_once_it_is_lost() {
    let (core, mut d) = connected().await;
    asks_nothing_more(&core, &mut d).await;
    assert_eq!(build_said(&core).await, Some(as_0_1_1::build()));
    drop(d);
    let mut said = core.said.build.subscribe();
    let lost = tokio::time::timeout(Duration::from_secs(10), said.wait_for(Option::is_none)).await;
    assert!(lost.is_ok(), "the build of a lost connection is still known");
}

/// The build the client knows once its connection has said one.
async fn build_said(core: &Core) -> Option<proto::Build> {
    let mut said = core.said.build.subscribe();
    let known = tokio::time::timeout(Duration::from_secs(10), said.wait_for(Option::is_some)).await;
    known.expect("its build was never known").unwrap().clone()
}

/// The capabilities a daemon of 0.1.1 lists.
fn legacy_capabilities() -> Vec<String> {
    proto::legacy::CAPABILITIES.iter().map(|c| c.to_string()).collect()
}

/// The client asks nothing it hasn't been asked to: what it asks next is
/// what the test asks, answered.
async fn asks_nothing_more(core: &Arc<Core>, d: &mut Daemon) {
    let asking = tokio::spawn({
        let core = core.clone();
        async move { core.last_update().await }
    });
    let (0, ClientMsg::LastUpdate { id }) = d.next().await else { panic!("something else was asked") };
    d.send(0, &ServerMsg::LastUpdate { id, update: None }).await;
    asking.await.unwrap().unwrap();
}
