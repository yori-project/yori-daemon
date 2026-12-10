//! Orchestration in major 1: a key this build can't press, a screen past a
//! terminal's size or a helper missing refuses that message alone, naming
//! what was wrong; which terminal a connection was made from may be none.

use crate::m1::{Refusal, Request, Told, decode_request, decode_told, encode_client};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, KeyPress, NamedKey, ServerMsg};
use prost::Message as _;
use wire::from_daemon::Message as FromDaemon;
use wire::named_key::{Key, Named};
use wire::to_daemon::Message as ToDaemon;

/// Why `Keys`, with id 6, pressing `key`, is refused alone.
fn keys_refused(key: Option<Key>) -> String {
    let press = wire::KeyPress { key: Some(wire::NamedKey { key }), ctrl: false, alt: false, shift: false };
    let keys = ToDaemon::Keys(wire::Keys { terminal: "api".into(), keys: vec![press] });
    let frame = wire::ToDaemon { channel: 0, id: 6, message: Some(keys) }.encode_to_vec();
    match decode_request(&frame).unwrap() {
        Request::Refused(Refusal { id: 6, why }) => why,
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn a_key_this_build_cant_press_refuses_its_keys_alone() {
    assert_eq!(keys_refused(Some(Key::Char(0xd800))), "0xd800 isn't a character");
    assert_eq!(keys_refused(Some(Key::Function(300))), "function key 300 is past 255");
    assert_eq!(keys_refused(Some(Key::Named(40))), "key 40 isn't one this release knows", "a later release's");
    assert_eq!(keys_refused(Some(Key::Named(Named::Unspecified.into()))), "a key is missing");
    assert_eq!(keys_refused(None), "a key is missing");
}

#[test]
fn every_named_key_goes_each_way() {
    let named = [NamedKey::Enter, NamedKey::PageDown, NamedKey::Right, NamedKey::Char('`'), NamedKey::F(12)];
    let keys: Vec<KeyPress> = named.iter().map(|&key| KeyPress { key, ctrl: true, alt: false, shift: true }).collect();
    let msg = ClientMsg::Keys { id: 3, terminal: "api/1".into(), keys };
    let frame = encode_client(0, &msg).expect("major 1 carries it");
    assert_eq!(decode_request(&frame).unwrap(), Request::Message { channel: 0, msg });
}

/// Why `message`, answering request 8, can't be read by a client.
fn unreadable(message: FromDaemon) -> String {
    let frame = wire::FromDaemon { channel: 0, id: 8, message: Some(message) }.encode_to_vec();
    match decode_told(&frame).unwrap() {
        Told::Unreadable { channel: 0, id: 8, why, .. } => why,
        other => panic!("read as {other:?}"),
    }
}

#[test]
fn an_answer_missing_its_helper_or_past_a_terminals_size_is_unreadable_naming_it() {
    let parent = Some(wire::Placed { id: 1, address: "api/1".into() });
    assert_eq!(unreadable(FromDaemon::Ran(wire::Ran { helper: None, parent })), "the helper is missing");
    let text = wire::ScreenText { cursor_row: 70_000, ..Default::default() };
    assert_eq!(unreadable(FromDaemon::Text(text)), "the cursor's row 70000 is past 65535");
}

#[test]
fn a_connection_made_outside_every_terminal_is_told_it_was_made_from_none() {
    let frame = wire::FromDaemon { channel: 0, id: 4, message: Some(FromDaemon::Caller(wire::CalledFrom::default())) };
    let told = decode_told(&frame.encode_to_vec()).unwrap();
    assert_eq!(told, Told::Message { channel: 0, msg: ServerMsg::Caller { id: 4, caller: None } });
}
