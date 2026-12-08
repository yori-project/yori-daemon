//! The latest release a machine's daemon tells, against a
//! daemon the test plays: what `Client::latest_release` keeps of it.

use crate::support::within;
use yori_client::fake::{self, proto};
use yori_client::{Client, Feature};

/// The daemon tells `latest`, and the client's news of it is that.
async fn told(d: &mut fake::FakeDaemon, client: &Client, latest: Option<&str>) {
    let mut news = client.latest_release();
    d.send(0, &proto::ServerMsg::Release { latest: latest.map(str::to_string) }).await;
    let heard = within("hearing of the release", news.next()).await;
    assert_eq!(heard, Some(latest.map(str::to_string)));
    assert_eq!(client.latest_release().now().as_deref(), latest);
}

#[tokio::test]
async fn release_told_by_the_daemon_is_kept_as_it_changes() {
    let (client, mut d) = fake::client(proto::PROTOCOL_VERSION, 1).await.unwrap();
    assert!(client.can(Feature::Release));
    assert_eq!(client.latest_release().now(), None, "before the daemon tells any");
    told(&mut d, &client, Some("0.4.18")).await;
    told(&mut d, &client, Some("0.4.19")).await;
    // The same one again is no news: the next news is the one after.
    let mut news = client.latest_release();
    d.send(0, &proto::ServerMsg::Release { latest: Some("0.4.19".into()) }).await;
    d.send(0, &proto::ServerMsg::Release { latest: Some("0.4.20".into()) }).await;
    assert_eq!(within("the next release", news.next()).await, Some(Some("0.4.20".into())));
}

#[tokio::test]
async fn release_told_is_kept_through_a_reconnect_and_forgotten_for_a_daemon_that_tells_none() {
    let (client, mut d) = fake::client(proto::PROTOCOL_VERSION, 1).await.unwrap();
    told(&mut d, &client, Some("0.4.18")).await;
    // The same daemon again: still known until it tells again.
    let mut again = fake::reconnect(&client, proto::PROTOCOL_VERSION, 2, Vec::new()).await.unwrap();
    assert_eq!(client.latest_release().now().as_deref(), Some("0.4.18"));
    told(&mut again, &client, None).await;
    told(&mut again, &client, Some("0.4.18")).await;
    // A daemon from before it tells of releases: nothing is known of one.
    let older = proto::RELEASE_SINCE - 1;
    let _before = fake::reconnect(&client, older, 3, Vec::new()).await.unwrap();
    assert!(!client.can(Feature::Release));
    assert_eq!(client.latest_release().now(), None);
}
