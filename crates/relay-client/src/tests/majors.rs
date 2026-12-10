//! What a relay of a newer release may say, in either protocol major: a
//! reason for a refusal this release doesn't know, and capabilities, which
//! this release reads within their bounds. Major 1's frames are written here
//! byte by byte, as a newer relay's encoder would write them: this release's
//! own has no words for what it doesn't know.

use super::*;
use crate::Failed;
use crate::prove::NotProved;
use yori_relay_protocol::capabilities::{LONGEST, MOST};
use yori_relay_protocol::frame::{DialRefused, ListenRefused, Refused};

/// `FromRelay`'s fields, in major 1's schema: each kind is one.
const CHALLENGE: u32 = 1;
const REFUSED: u32 = 3;
const NOT_LISTENING: u32 = 5;
const NOT_DIALED: u32 = 7;

/// A refusal's reason past the last any release of major 1 has given yet.
const LATER_REASON: u64 = 9;

#[tokio::test]
async fn a_proof_refused_for_a_reason_this_release_doesnt_know_is_said_as_that_in_either_major() {
    let refusals = [
        (Major::One, control(REFUSED, &varint_field(1, LATER_REASON))),
        // The only reason legacy has that this release doesn't know: the
        // version refusal of the relays of 0.4.38 (`Refused` is kind 2,
        // `Version` its first reason, then the relay's version).
        (Major::Legacy, vec![0, 2, 0, 9]),
    ];
    for (major, refusal) in refusals {
        let Err(not) = proof_answered_with(major, refusal).await else { panic!("proved in {major:?}") };
        assert_eq!((not.why, not.refused), (Why::ProofRefusedUnknown, Some(Refused::Unknown)), "{major:?}");
    }
}

#[tokio::test]
async fn a_listen_or_a_dial_refused_for_a_reason_this_release_doesnt_know_is_said_as_that_and_the_connection_goes_on() {
    let key = DeviceKey::generate().unwrap();
    let (connection, mut events, mut relay, _secret) = connected(&key).await;
    let (listened, ()) = tokio::join!(connection.listen(), async {
        assert_eq!(relay.heard_but_pings().await, Wire::Control(ToRelay::Listen));
        relay.says_bytes(control(NOT_LISTENING, &varint_field(1, LATER_REASON))).await;
    });
    assert_eq!(listened, Err(Failed::Refused(ListenRefused::Unknown)));

    let to = DeviceKey::generate().unwrap().public();
    let (dialed, ()) = tokio::join!(connection.dial(to), async {
        let Wire::Control(ToRelay::Dial { ask, .. }) = relay.heard_but_pings().await else { panic!("no dial") };
        let not_dialed = [varint_field(1, u64::from(ask)), varint_field(2, LATER_REASON)].concat();
        relay.says_bytes(control(NOT_DIALED, &not_dialed)).await;
    });
    assert_eq!(dialed, Err(Failed::Refused(DialRefused::Unknown)));

    relay.packet(3, b"after them").await;
    let heard = tokio::time::timeout(Duration::from_secs(5), next_heard(&mut events)).await.expect("nothing came");
    assert_eq!(heard, Some(Event::Packet { dial: DialId(3), packet: Bytes::from_static(b"after them") }));
}

#[tokio::test]
async fn a_challenge_listing_capabilities_within_their_bounds_is_proved_to_and_one_past_them_broke_the_protocol() {
    let longest = |i: usize| format!("{i:x>LONGEST$}");
    let most: Vec<String> = (0..MOST).map(longest).collect();
    assert!(proof_challenged_with(challenge_listing(&most)).await.is_ok(), "the most wasn't taken");
    let past = [(0..=MOST).map(|i| i.to_string()).collect(), vec!["x".repeat(LONGEST + 1)]];
    for names in past {
        let Err(not) = proof_challenged_with(challenge_listing(&names)).await else {
            panic!("proved to a relay listing {} names, the longest {} bytes", names.len(), names[0].len())
        };
        let Why::Failed(said) = &not.why else { panic!("{:?}", not.why) };
        assert!(said.to_string().contains("past their bounds"), "{said}");
        assert_eq!(not.refused, None);
    }
}

/// What came of a proof to a relay by hand in `major` that challenges
/// as a relay does and answers the proof with `answer`.
async fn proof_answered_with(major: Major, answer: Vec<u8>) -> Result<(), NotProved> {
    proof_to(major, async |relay: &mut RelayByHand| {
        relay.challenges().await;
        relay.says_bytes(answer).await;
    })
    .await
}

/// What came of a proof to a relay by hand in major 1 that opens with
/// `challenge`, and takes the proof if one comes.
async fn proof_challenged_with(challenge: Vec<u8>) -> Result<(), NotProved> {
    proof_to(Major::One, async |relay: &mut RelayByHand| {
        relay.says_bytes(challenge).await;
        if matches!(relay.read.next().await, Some(Ok(_))) {
            relay.proves(Secret::new().unwrap()).await;
        }
    })
    .await
}

/// What came of a proof to a relay by hand in `major` that says what
/// `relay_says` does.
async fn proof_to(major: Major, relay_says: impl AsyncFnOnce(&mut RelayByHand)) -> Result<(), NotProved> {
    let key = DeviceKey::generate().unwrap();
    let (opened, mut relay) = opened_in(major);
    let known = KnownAs::Name(HOST.to_string());
    let (proved, ()) = tokio::join!(proven(opened, &key, None, &known), relay_says(&mut relay));
    proved.map(drop)
}

/// A challenge listing `names`, in major 1.
fn challenge_listing(names: &[String]) -> Vec<u8> {
    let nonce = bytes_field(1, &[1; 32]);
    let listed = names.iter().map(|name| bytes_field(2, name.as_bytes()));
    control(CHALLENGE, &std::iter::once(nonce).chain(listed).collect::<Vec<_>>().concat())
}

/// The stream's frame in major 1 holding a `FromRelay` of the kind
/// `field`, its message `body`.
fn control(field: u32, body: &[u8]) -> Vec<u8> {
    bytes_field(1, &bytes_field(field, body))
}

/// Protocol Buffers' length-delimited field `field` holding `bytes`.
fn bytes_field(field: u32, bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![field_key(field)];
    varint(bytes.len() as u64, &mut out);
    out.extend_from_slice(bytes);
    out
}

/// Protocol Buffers' varint field `field` holding `value`.
fn varint_field(field: u32, value: u64) -> Vec<u8> {
    let mut out = vec![u8::try_from(field << 3).unwrap()];
    varint(value, &mut out);
    out
}

/// The key of a length-delimited field numbered below 16.
fn field_key(field: u32) -> u8 {
    u8::try_from((field << 3) | 2).unwrap()
}

fn varint(mut value: u64, out: &mut Vec<u8>) {
    while value >= 0x80 {
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}
