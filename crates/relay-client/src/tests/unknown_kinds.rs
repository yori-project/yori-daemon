//! Frames of kinds this build doesn't know, from a newer relay, are passed
//! over before the relay takes the proof and after; a relay saying it didn't
//! understand this build is one that broke the protocol, as this build sends no
//! kind a relay doesn't know.

use super::*;
use yori_relay_protocol::frame::Kinds as _;

/// A control frame of kind 13, one past a relay's last, with fields this
/// build can't read.
const UNKNOWN_KIND: &[u8] = &[0, 13, 0xff, 0xff];

#[tokio::test]
async fn a_frame_of_an_unknown_kind_before_proved_is_passed_over_and_the_proof_is_taken() {
    let key = DeviceKey::generate().unwrap();
    let (first, mut relay) = opened();
    let known = KnownAs::Name(HOST.to_string());
    let (proved, ()) = tokio::join!(proven(first, &key, None, &known), async {
        assert_eq!(relay.challenges().await, None);
        relay.write.send(Bytes::from_static(UNKNOWN_KIND)).await.unwrap();
        relay.proves(Secret::new().unwrap()).await;
    });
    assert!(proved.is_ok(), "the proof wasn't taken");
}

#[tokio::test]
async fn a_frame_of_an_unknown_kind_once_connected_is_passed_over_and_what_follows_is_read() {
    let key = DeviceKey::generate().unwrap();
    let (_connection, mut events, mut relay, _secret) = connected(&key).await;
    relay.write.send(Bytes::from_static(UNKNOWN_KIND)).await.unwrap();
    relay.packet(3, b"after it").await;
    let heard = tokio::time::timeout(Duration::from_secs(5), next_heard(&mut events)).await.expect("nothing came");
    assert_eq!(heard, Some(Event::Packet { dial: DialId(3), packet: Bytes::from_static(b"after it") }));
}

#[tokio::test]
async fn not_understood_from_a_relay_ends_the_connection() {
    let key = DeviceKey::generate().unwrap();
    let (_connection, mut events, mut relay, _secret) = connected(&key).await;
    relay.says(Wire::Control(FromRelay::NotUnderstood { kind: ToRelay::COUNT })).await;
    let ended =
        tokio::time::timeout(Duration::from_secs(5), next_heard(&mut events)).await.expect("the connection went on");
    assert_eq!(ended, None);
}
