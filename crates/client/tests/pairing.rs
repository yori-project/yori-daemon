//! Pairing through the client crate with a daemon that can't carry it
//! out: a `y1:` address goes through a relay, which a daemon from before
//! relays can't dial, so it is refused here, in words, and nothing is
//! sent.

use std::time::Duration;
use yori_client::fake;
use yori_client::{Error, PairWith};
use yori_proto as proto;

#[tokio::test]
async fn pairing_at_a_y1_address_is_refused_before_a_daemon_from_before_relays_is_asked() {
    let (client, mut older) = fake::client(proto::RELAY_SINCE - 1, 1).await.unwrap();
    let key = yori_net::DeviceKey::generate().unwrap().public();
    let at = format!("y1:{key}@relay.example.org");
    let paired = tokio::time::timeout(Duration::from_secs(10), client.pair(&at, PairWith::default())).await;
    let paired = paired.expect("the pairing never ended");
    assert!(
        matches!(&paired, Err(Error::NotAnswered(why)) if why.contains("from before relays")),
        "{:?}",
        paired.err()
    );
    let asked = tokio::time::timeout(Duration::from_millis(200), older.next()).await;
    assert!(asked.is_err(), "the older daemon was asked {asked:?}");
}
