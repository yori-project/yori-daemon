//! Legacy held to the golden bytes captured from 0.1.1 (`golden/0.1.1/`):
//! each of legacy's samples is the body of its golden file, whose header
//! is the kind's magic and format 1, and the body decodes to it. These
//! stay as long as legacy does. The capture itself, through the client's
//! own writers, is `session_chat::golden`'s.

use super::samples::{self, golden};
use super::{FORMAT, cannot_follow, chat_state, chats_record, kept, known, let_in, stillborn};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fmt::Debug;
use yori_golden::variant_names;

#[test]
fn legacy_holds_a_chats_state() {
    legacy_holds(samples::CHAT_STATE, chat_state::MAGIC, &samples::chat_state());
}

#[test]
fn legacy_holds_the_devices_let_in() {
    legacy_holds(samples::LET_IN, let_in::MAGIC, &samples::let_in());
}

#[test]
fn legacy_holds_a_sessions_chats() {
    legacy_holds(samples::CHATS, chats_record::MAGIC, &samples::chats_record());
}

#[test]
fn legacy_holds_a_sessions_known_devices() {
    legacy_holds(samples::KNOWN, known::MAGIC, &samples::known());
}

#[test]
fn legacy_holds_what_a_home_cant_follow_for_every_reason() {
    for (file, mark) in samples::cannot_follow() {
        legacy_holds(&file, cannot_follow::MAGIC, &mark);
    }
    let files = golden().names(samples::CANNOT_FOLLOW);
    assert_eq!(files.len(), variant_names::<cannot_follow::CannotFollow>().len(), "reasons legacy lacks");
}

#[test]
fn legacy_holds_a_kept_chats_file() {
    legacy_holds(samples::KEPT, kept::MAGIC, &samples::kept());
}

#[test]
fn legacy_holds_a_stillborn_message() {
    legacy_holds(samples::STILLBORN, stillborn::MAGIC, &samples::stillborn());
}

/// The golden `file` is a file of the kind `magic` names, in format 1,
/// whose body is `sample` encoded, and it decodes to `sample`.
fn legacy_holds<L: Serialize + DeserializeOwned + PartialEq + Debug>(file: &str, magic: &[u8; 8], sample: &L) {
    let kept = golden().read(file);
    let (header, body) = kept.split_at_checked(magic.len() + size_of::<u32>()).expect(file);
    assert_eq!(header, [&magic[..], &FORMAT.to_be_bytes()].concat(), "{file}: not legacy's header");
    assert_eq!(postcard::to_stdvec(sample).expect("encoding"), body, "{file}: legacy encodes otherwise");
    let (read, rest) = postcard::take_from_bytes::<L>(body).expect(file);
    assert!(rest.is_empty(), "{file}: bytes after its body");
    assert_eq!(&read, sample, "{file}: legacy reads otherwise");
}
