//! Whether a client's connection serves, against a daemon the test plays,
//! each step when the test says: a connection that ends is lost; a client
//! closed for good is lost at once and stays lost, even when a connection
//! it was making is made after; and one that takes the place of another
//! is serving again, the next one, never lost between.

use super::major_one::{OneDaemon, Welcomed, establishing_on};
use super::*;
use crate::Connection;
use crate::fake::in_major_one;
use crate::v17::link::Link;

#[tokio::test]
async fn a_connection_that_ends_is_lost() {
    let (core, d) = connected().await;
    assert_eq!(now(&core), Connection::Serving { nth: 1 });
    drop(d);
    let mut told = core.connection.subscribe();
    let lost = tokio::time::timeout(Duration::from_secs(10), told.wait_for(|c| c.now() == Connection::Lost)).await;
    assert!(lost.is_ok(), "an ended connection is still said serving");
}

#[tokio::test]
async fn a_client_closed_for_good_is_lost_at_once_and_stays_lost() {
    let (core, _d) = connected().await;
    let old = core.current().unwrap();
    core.close_now();
    assert_eq!(now(&core), Connection::Lost, "lost as close_now returns, not once its reader ends");
    reader_done(old).await;
    assert_eq!(now(&core), Connection::Lost);
}

#[tokio::test]
async fn a_connection_made_while_the_client_closes_for_good_is_never_said_serving() {
    let core = new_core();
    let closing = |mut d: OneDaemon, id| {
        let core = core.clone();
        async move {
            core.close_now();
            d.send(0, &empty_snapshot(id)).await;
            d
        }
    };
    let (established, _d) = establishing_on(&core, welcomed(), closing).await;
    established.unwrap();
    assert_eq!(now(&core), Connection::Lost);
}

#[tokio::test]
async fn a_connection_taking_the_place_of_another_is_the_next_serving_never_lost_between() {
    let (core, _first) = connected().await;
    let old = core.current().unwrap();
    let answering = |mut d: OneDaemon, id| async move {
        d.send(0, &empty_snapshot(id)).await;
        d
    };
    let (established, _second) = establishing_on(&core, welcomed(), answering).await;
    established.unwrap();
    assert_eq!(now(&core), Connection::Serving { nth: 2 });
    // The connection it took the place of has ended, its reader with it:
    // still serving.
    reader_done(old).await;
    assert_eq!(now(&core), Connection::Serving { nth: 2 });
}

/// What `core` says of its connection now.
fn now(core: &Core) -> Connection {
    core.connection.borrow().now()
}

/// A daemon in major 1 welcoming a client with every registered
/// capability.
fn welcomed() -> Welcomed {
    let capabilities = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let build =
        proto::Build { release: in_major_one::RELEASE.into(), build: "played".into(), made: proto::Made::Unsaid };
    Welcomed { transport: LOCAL, capabilities, build }
}

fn empty_snapshot(id: u64) -> ServerMsg {
    ServerMsg::Snapshot { id: Some(id), epoch: 1, seq: 0, sessions: Vec::new(), pins: None }
}

/// `link` has ended and its reader and writer are done with it: whatever
/// its end changes has changed.
async fn reader_done(link: Arc<Link>) {
    let done = async {
        while Arc::strong_count(&link) > 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), done).await.expect("its reader never ended");
}
