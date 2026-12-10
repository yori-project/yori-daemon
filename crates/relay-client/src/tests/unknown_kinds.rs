//! Frames of kinds this release doesn't know, from a newer relay, are passed
//! over before the relay takes the proof and after, in either protocol
//! major; a relay saying it didn't understand this release is one that broke
//! the protocol, as this release sends no kind a relay doesn't know.

use super::*;

/// A control frame of a kind past a relay's last in `major`, with fields
/// this release can't read: in legacy kind 13, in major 1 field 14 of
/// `FromRelay`, inside the stream's frame.
fn unknown_kind(major: Major) -> &'static [u8] {
    match major {
        Major::Legacy => &[0, 13, 0xff, 0xff],
        Major::One => &[0x0a, 0x04, 0x72, 0x02, 0xff, 0xff],
    }
}

#[tokio::test]
async fn a_frame_of_an_unknown_kind_before_proved_is_passed_over_and_the_proof_is_taken() {
    for major in SPOKEN {
        let key = DeviceKey::generate().unwrap();
        let (first, mut relay) = opened_in(major);
        let known = KnownAs::Name(HOST.to_string());
        let (proved, ()) = tokio::join!(proven(first, &key, None, &known), async {
            assert_eq!(relay.challenges().await, None);
            relay.says_bytes(unknown_kind(major)).await;
            relay.proves(Secret::new().unwrap()).await;
        });
        assert!(proved.is_ok(), "the proof wasn't taken in {major:?}");
    }
}

#[tokio::test]
async fn a_frame_of_an_unknown_kind_once_connected_is_passed_over_and_what_follows_is_read() {
    for major in SPOKEN {
        let key = DeviceKey::generate().unwrap();
        let (_connection, mut events, mut relay, _secret) = connected_in(&key, 90, major).await;
        relay.says_bytes(unknown_kind(major)).await;
        relay.packet(3, b"after it").await;
        let heard = tokio::time::timeout(Duration::from_secs(5), next_heard(&mut events)).await.expect("nothing came");
        assert_eq!(
            heard,
            Some(Event::Packet { dial: DialId(3), packet: Bytes::from_static(b"after it") }),
            "{major:?}"
        );
    }
}

#[tokio::test]
async fn not_understood_from_a_relay_ends_the_connection() {
    for major in SPOKEN {
        let key = DeviceKey::generate().unwrap();
        let (_connection, mut events, mut relay, _secret) = connected_in(&key, 90, major).await;
        relay.says(Wire::Control(FromRelay::NotUnderstood { kind: 10 })).await;
        let ended = tokio::time::timeout(Duration::from_secs(5), next_heard(&mut events)).await;
        assert_eq!(ended.expect("the connection went on"), None, "{major:?}");
    }
}
