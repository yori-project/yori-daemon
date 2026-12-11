//! A client's connection to its machine's daemon, as it tells it
//! (`Client::connection`): this machine's own daemon, restarted under a
//! connected client, is said made again once, after the client serves
//! again, though the machine's state stays local throughout.

use crate::support::{Machine, within};
use yori_client::Connection;

#[tokio::test]
async fn a_daemon_restarted_under_a_client_is_said_made_again_once_when_the_client_serves_again() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    let mut told = client.connection();
    assert_eq!(told.now(), Connection::Serving { nth: 1 });

    let said = m.restart();
    assert!(said.contains("restarted onto"), "{said}");
    let mut seen = Vec::new();
    while !matches!(seen.last(), Some(Connection::Serving { .. })) {
        seen.push(within("the connection made again", told.next()).await.expect("the client shut down"));
    }
    assert_eq!(seen.last(), Some(&Connection::Serving { nth: 2 }), "{seen:?}");
    // Serving: a request is answered at once, and nothing is made again
    // after it.
    within("a listing once serving", client.list_folder("")).await.expect("listed");
    assert_eq!(told.now(), Connection::Serving { nth: 2 });
}
