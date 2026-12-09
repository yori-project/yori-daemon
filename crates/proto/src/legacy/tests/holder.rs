//! The holder protocol at revision 9: the hello, and every message each
//! way. A variant's bytes are the same in every revision that has it, so
//! these are the older revisions' too.

use super::{golden, release_agrees, release_agrees_on_every_variant};
use crate::legacy::{PROTOCOL_VERSION, holder};
use yori_golden::{debug, legacy_holds, legacy_holds_every_variant, samples};

#[test]
fn legacy_holds_the_hello() {
    legacy_holds(&golden(), "holder/Hello.bin", &samples::<holder::Hello>());
}

#[test]
fn legacy_holds_every_message_to_a_holder() {
    legacy_holds_every_variant::<holder::ToHolder>(&golden(), "holder/ToHolder");
}

#[test]
fn legacy_holds_every_message_from_a_holder() {
    legacy_holds_every_variant::<holder::FromHolder>(&golden(), "holder/FromHolder");
}

#[test]
fn release_agrees_on_the_hello() {
    release_agrees("holder/Hello.bin", PROTOCOL_VERSION, || {
        (samples::<holder::Hello>(), samples::<crate::holder::Hello>())
    });
}

#[test]
fn release_agrees_on_every_message_to_a_holder() {
    release_agrees_on_every_variant::<holder::ToHolder, crate::holder::ToHolder>("holder/ToHolder", PROTOCOL_VERSION);
}

#[test]
fn release_agrees_on_every_message_from_a_holder() {
    release_agrees_on_every_variant::<holder::FromHolder, crate::holder::FromHolder>(
        "holder/FromHolder",
        PROTOCOL_VERSION,
    );
}

#[test]
fn legacy_holds_a_message_in_its_frame() {
    let kept = golden().read(FRAME_FILE);
    let body = postcard::to_stdvec(&framed()).expect("encoding");
    assert_eq!(holder::frame(&body).expect("its frame"), kept, "legacy frames otherwise");
    let (body, rest) = holder::unframe(&kept).expect("a frame");
    assert!(rest.is_empty(), "bytes after the frame");
    assert_eq!(postcard::from_bytes::<holder::ToHolder>(body).expect("decoding"), framed());
}

#[tokio::test]
async fn release_agrees_on_a_message_in_its_frame() {
    let kept = holder::frame(&postcard::to_stdvec(&framed()).expect("encoding")).expect("its frame");
    let mut reader = crate::holder::reader(&kept[..]);
    let read: crate::holder::ToHolder = crate::recv(&mut reader).await.expect("a frame").expect("a message");
    assert_eq!(debug(&read), debug(&framed()), "0.1.1 reads otherwise");
    let mut sent = crate::holder::writer(Vec::new());
    crate::send(&mut sent, &read).await.expect("sending");
    assert_eq!(sent.get_ref(), &kept, "0.1.1 frames otherwise");
    golden().check(FRAME_FILE, sent.get_ref());
}

const FRAME_FILE: &str = "holder/frame.bin";

/// What a holder is sent most: a terminal's input.
fn framed() -> holder::ToHolder {
    holder::ToHolder::Input { id: 3, bytes: b"ls\r".to_vec() }
}
