//! The files of the chat folder kept as they are (the counters, marks and
//! ids with no format of their own), written by the client's writers from
//! fixed values and held to their golden bytes (`golden/0.1.1/chat/`) for
//! good, since their layout never changes.

use super::{AT, CHAT, COUNTER, MACHINE, locked, session, written};
use crate::legacy::samples::golden;
use crate::session_chat::folder::chat::sent_counters::SentCounterFiles;
use crate::session_chat::folder::chat_folder::hex;
use crate::session_chat::folder::kept_chat::{forgotten, retention};
use crate::session_chat::scratch::ScratchHome;
use std::path::Path;
use std::sync::Arc;
use yori_chat::{ChatId, SentCounters as _, Time};

#[test]
fn as_is_a_chats_sent_counter() {
    let home = ScratchHome::new();
    let mut counters = SentCounterFiles::new(Arc::new(locked(&home)));
    counters.record(&ChatId::from_bytes(CHAT.to_vec()), COUNTER).unwrap();
    as_is(&home, &Path::new("chats").join(hex(&CHAT)).join("sent"), "chat/sent.bin");
}

#[test]
fn as_is_when_a_session_was_gone() {
    let home = ScratchHome::new();
    let locked = locked(&home);
    session().hold_chat(&locked, &CHAT).unwrap();
    retention::mark_gone(&locked, &session(), Time::from_unix_millis(AT)).unwrap();
    as_is(&home, &session().gone(), "chat/gone.bin");
}

#[test]
fn as_is_when_a_machine_was_forgotten() {
    let home = ScratchHome::new();
    forgotten::mark(&locked(&home), &MACHINE, Time::from_unix_millis(AT)).unwrap();
    as_is(&home, &Path::new("forgotten").join(hex(&MACHINE)), "chat/forgotten.bin");
}

#[test]
fn as_is_the_chat_a_session_holds() {
    let home = ScratchHome::new();
    session().hold_chat(&locked(&home), &CHAT).unwrap();
    as_is(&home, &session().folder().join("chat"), "chat/chat.bin");
}

#[test]
fn as_is_a_session_waited_in() {
    let home = ScratchHome::new();
    session().wait(&locked(&home)).unwrap();
    as_is(&home, &session().folder().join("waiting"), "chat/waiting.bin");
}

/// The file `name` of `home`'s chat folder is the golden file
/// `golden_file` (or, with `YORI_GOLDEN=write`, is written as it).
fn as_is(home: &ScratchHome, name: &Path, golden_file: &str) {
    golden().check(golden_file, &written(home, name));
}
