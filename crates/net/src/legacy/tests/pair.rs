//! Pairing and joining at pairing version 3: every message, both
//! purposes, a home relay with a pin, and a message in its frame.

use super::golden;
use crate::legacy::pair::{Hello, Msg, Purpose, VERSION};
use crate::legacy::relay::RelayAddress;
use tokio::io::AsyncReadExt as _;
use yori_golden::{debug, legacy_holds, legacy_holds_every_variant, release_agrees_on_every_variant, release_reads};

/// The home relay with a pin: its text is the most legacy's bytes say of
/// a relay.
const PINNED_FILE: &str = "pair/home-relay-pinned.bin";

/// A `Hello` as it goes on the stream, in its frame.
const FRAME_FILE: &str = "pair/frame.bin";

#[test]
fn legacy_holds_every_pairing_message() {
    legacy_holds_every_variant::<Msg>(&golden(), "pair/Msg");
}

#[test]
fn legacy_holds_both_purposes() {
    legacy_holds_every_variant::<Purpose>(&golden(), "pair/Purpose");
}

#[test]
fn legacy_holds_a_home_relay_with_a_pin() {
    legacy_holds(&golden(), PINNED_FILE, &[pinned()]);
}

#[test]
fn legacy_holds_a_message_in_its_frame() {
    let kept = golden().read(FRAME_FILE);
    assert_eq!(framed().framed().expect("framing"), kept, "legacy frames otherwise");
    let (length, message) = kept.split_at(4);
    assert_eq!(u32::from_be_bytes(length.try_into().expect("four bytes")) as usize, message.len());
    assert_eq!(Msg::decode(message).expect("the message"), framed());
}

#[test]
fn release_agrees_on_every_pairing_message() {
    release_agrees_on_every_variant::<Msg, crate::pair::Msg>(&golden(), "pair/Msg", shown);
}

#[test]
fn release_agrees_on_both_purposes() {
    release_agrees_on_every_variant::<Purpose, crate::pair::Purpose>(&golden(), "pair/Purpose", debug);
}

#[test]
fn release_agrees_on_a_home_relay_with_a_pin() {
    release_reads::<_, crate::pair::Msg>(&golden(), PINNED_FILE, &[pinned()], shown);
}

#[tokio::test]
async fn release_agrees_on_a_message_in_its_frame() {
    let legacy = framed().framed().expect("framing");
    let release = crate::pair::Msg::decode(&legacy[4..]).expect("the message");
    assert_eq!(debug(&release), format!("{:?}", framed()), "0.1.1 reads legacy's bytes otherwise");
    let (ours, mut theirs) = tokio::io::duplex(crate::pair::MAX_MESSAGE * 2);
    let mut wire = crate::pair::Wire::new(tokio::io::empty(), ours);
    wire.send(&release).await.expect("sending");
    drop(wire);
    let mut sent = Vec::new();
    theirs.read_to_end(&mut sent).await.expect("reading what was sent");
    assert_eq!(sent, legacy, "0.1.1 frames otherwise");
    golden().check(FRAME_FILE, &sent);
}

/// 0.1.1's message as legacy's `Debug` shows it: a home relay by its
/// text, which is all legacy keeps of one.
fn shown(msg: &crate::pair::Msg) -> String {
    match msg {
        crate::pair::Msg::HomeRelay(Some(at)) => debug(&Msg::HomeRelay(Some(RelayAddress(at.to_string())))),
        other => debug(other),
    }
}

fn pinned() -> Msg {
    Msg::HomeRelay(Some(RelayAddress(format!("203.0.113.7:8443#sha256:{}", "ab".repeat(32)))))
}

/// A pairing's first message, both ways.
fn framed() -> Msg {
    Msg::Hello(Hello {
        version: VERSION,
        purpose: Purpose::Pair { both: true },
        name: "laptop".into(),
        user: "alice".into(),
        addresses: vec!["192.0.2.4:4710".into()],
    })
}
