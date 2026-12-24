//! The holder protocol at revision 9: the hello, and every message each
//! way. A variant's bytes are the same in every revision that has it, so
//! these are the older revisions' too. This crate's own holder types are
//! no longer 0.1.1's (a holder of this build speaks major 1), so the
//! golden bytes alone hold legacy's.

use super::golden;
use crate::holder as own;
use crate::legacy::holder;
use yori_golden::{decode_in_a_row, encode_in_a_row, legacy_holds, legacy_holds_every_variant, samples};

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
fn legacy_holds_a_message_in_its_frame() {
    let kept = golden().read(FRAME_FILE);
    let body = postcard::to_stdvec(&framed()).expect("encoding");
    assert_eq!(holder::frame(&body).expect("its frame"), kept, "legacy frames otherwise");
    let (body, rest) = holder::unframe(&kept).expect("a frame");
    assert!(rest.is_empty(), "bytes after the frame");
    assert_eq!(postcard::from_bytes::<holder::ToHolder>(body).expect("decoding"), framed());
}

const FRAME_FILE: &str = "holder/frame.bin";

/// What a holder is sent most: a terminal's input.
fn framed() -> holder::ToHolder {
    holder::ToHolder::Input { id: 3, bytes: b"ls\r".to_vec() }
}

/// What a daemon of this build sends a holder of 0.1.1 that a terminal's
/// own messages don't: Yori's own message, made from 0.1.1's samples field
/// by field, says 0.1.1's bytes once converted.
#[test]
fn what_a_daemon_says_to_a_holder_of_legacy_converts_to_its_golden_bytes() {
    for name in ["Spawn", "Exec", "EndInput", "Release", "Retire"] {
        let file = format!("holder/ToHolder/{name}.bin");
        let kept = golden().read(&file);
        let samples: Vec<holder::ToHolder> = decode_in_a_row(&kept).expect("0.1.1's samples");
        let converted: Vec<holder::ToHolder> =
            samples.into_iter().map(|s| holder::ToHolder::try_from(own_of(s)).unwrap()).collect();
        assert_eq!(encode_in_a_row(&converted), kept, "{file}");
    }
}

/// Yori's own message with the fields of legacy's `msg`, named one by one.
fn own_of(msg: holder::ToHolder) -> own::ToHolder {
    match msg {
        holder::ToHolder::Spawn { id, name, command, argv, cwd, env, cols, rows } => {
            own::ToHolder::Spawn { id, name, command, argv, cwd, env, cols, rows }
        }
        holder::ToHolder::Exec { id, argv, cwd, env, stdin } => own::ToHolder::Exec { id, argv, cwd, env, stdin },
        holder::ToHolder::EndInput { id } => own::ToHolder::EndInput { id },
        holder::ToHolder::Release { id } => own::ToHolder::Release { id },
        holder::ToHolder::Retire => own::ToHolder::Retire,
        other => panic!("not one of those this test converts: {other:?}"),
    }
}
