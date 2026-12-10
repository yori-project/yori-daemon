//! A step that writes, at the key of an item a later release of the file
//! major wrote and this release keeps whole, an item of its own: the item
//! is gone, and the step tells it once done, naming the file and the item.

use super::{Fixed, Machine};
use crate::session_chat::events::{ChatEvent, ChatFileKind, Replaced};
use crate::session_chat::folder::chat::chat_state::{Posting, Unordered};
use crate::session_chat::folder::chat_folder::hex;
use crate::session_chat::folder::clients::ClientId;
use crate::session_chat::work::step::Step;
use prost::encoding::{WireType, encode_key, encode_varint};
use std::sync::Arc;
use yori_proto::keeping::{ItemKey, NotUnderstood};

/// The ciphertext the later release's message set aside, and this one's.
const CIPHERTEXT: &[u8] = b"sealed alike";

#[test]
fn a_step_that_replaces_a_later_releases_item_tells_it_once_done() {
    let machine = Machine::new();
    let state = machine.home.file(&format!("chats/{}/state", hex(&machine.chat)));
    // A message set aside by a later release, posted a way this one
    // doesn't know (a `oneof` case it lacks).
    let unordered = [field(1, CIPHERTEXT), field(5, &field(3, b""))].concat();
    let mut file = std::fs::read(&state).unwrap();
    file.extend(field(6, &unordered));
    std::fs::write(&state, &file).unwrap();

    let place = machine.home.place.clone();
    let (_, told) = Step::run(&place, Arc::new(Fixed), |step| {
        let ours = Unordered {
            ciphertext: CIPHERTEXT.to_vec(),
            message: b"this release's".to_vec(),
            epoch: 0,
            by: ClientId::for_tests(1),
            posting: Posting::AsSealed,
        };
        step.change(&machine.chat, |state| state.unordered.push(ours))?;
        step.flush()
    })
    .unwrap();
    let item = NotUnderstood {
        list: "yori.files.m1.ChatState.unordered".into(),
        key: ItemKey::Bytes(CIPHERTEXT.to_vec()),
        inside: vec![],
    };
    assert_eq!(told, [ChatEvent::Replaced(Replaced::Items { file: ChatFileKind::State, items: vec![item] })]);
    let (_, again) = Step::run(&place, Arc::new(Fixed), |step| step.flush()).unwrap();
    assert_eq!(again, [], "told once, by the step that replaced it");
}

/// The field `number` holding `bytes`, as Protocol Buffers encode it.
fn field(number: u32, bytes: &[u8]) -> Vec<u8> {
    let mut field = Vec::new();
    encode_key(number, WireType::LengthDelimited, &mut field);
    encode_varint(bytes.len() as u64, &mut field);
    field.extend(bytes);
    field
}
