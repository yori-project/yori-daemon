//! The chat folder's files as the client's own writers write them, held
//! to the golden bytes captured from 0.1.1 (`golden/0.1.1/chat/`).
//!
//! - **0.1.1 and legacy** (`release_*`): the client's own types, which are
//!   still 0.1.1's, read legacy's sample of each kind of file to the same
//!   value, field by field (their serde shape, with every field and
//!   variant by name, since not every one of them has `Debug`), and encode
//!   it back alike; then the client's writer writes it into a scratch
//!   home, and the file is legacy's whole file, and the golden one. With
//!   `YORI_GOLDEN=write` they write the golden files instead. Once a
//!   client type stops being 0.1.1's, its test here goes, and the golden
//!   bytes alone hold legacy (`crate::legacy`'s tests).
//! - **Files kept as they are** (`as_is_*`): the counters, marks and ids
//!   with no format of their own, written by the client's writers from
//!   fixed values and held to their golden bytes for good, since their
//!   layout never changes.

use crate::legacy::samples::{self, framed, golden};
use crate::legacy::{cannot_follow, chat_state, chats_record, kept, known, let_in, stillborn};
use crate::session_chat::events::{Happened, MessageNumber};
use crate::session_chat::folder::chat::chat_state::{ChatState, ChatStates};
use crate::session_chat::folder::chat::sent_counters::SentCounterFiles;
use crate::session_chat::folder::chat_folder::{ChatFolder, Locked, hex};
use crate::session_chat::folder::kept_chat::kept::{Kept, KeptAt, KeptMessage, keep};
use crate::session_chat::folder::kept_chat::{forgotten, retention};
use crate::session_chat::folder::sessions::chats_record::ChatsRecord;
use crate::session_chat::folder::sessions::known::{Known, known_accepted, known_now};
use crate::session_chat::folder::sessions::let_in::LetIn;
use crate::session_chat::folder::sessions::session_files::{CannotFollowMark, SessionFiles};
use crate::session_chat::scratch::ScratchHome;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::path::Path;
use std::sync::Arc;
use yori_chat::store::{GroupState, GroupStateStorage as _};
use yori_chat::{ChatId, SentCounters as _, Time};
use zeroize::Zeroizing;

/// The machine and session whose files are written.
const MACHINE: [u8; 32] = [7; 32];
const SESSION: &str = "#1";
/// The chat whose files are written.
const CHAT: [u8; 32] = [5; 32];
/// The order a kept chat's file is named after.
const ORDER: u64 = 42;
/// The sequence a stillborn message is kept at, and the ciphertext it was
/// sealed as, which names its file.
const SEQUENCE: u64 = 3;
const CIPHERTEXT: &[u8] = b"sealed";
/// A counter, and a time in milliseconds since 1970, for the files that
/// hold one.
const COUNTER: u64 = 1234;
const AT: u64 = 1_700_000_000_123;

#[test]
fn release_writes_a_chats_state() {
    let legacy = samples::chat_state();
    let live: ChatState = release_reads(&legacy);
    let home = ScratchHome::new();
    let mut states = ChatStates::new(Arc::new(locked(&home)));
    let made = GroupState { id: CHAT.to_vec(), data: Zeroizing::new(Vec::new()) };
    states.write(made, Vec::new(), Vec::new()).unwrap();
    states.change(&CHAT, |state| *state = live).unwrap();
    states.flush().unwrap();
    let file = Path::new("chats").join(hex(&CHAT)).join("state");
    release_wrote(&home, &file, samples::CHAT_STATE, &framed(chat_state::MAGIC, &legacy));
}

#[test]
fn release_writes_the_devices_let_in() {
    let legacy = samples::let_in();
    let live: Vec<LetIn> = release_reads(&legacy);
    let home = ScratchHome::new();
    for one in live {
        super::let_in(&home.0, one).unwrap();
    }
    release_wrote(&home, Path::new("let-in"), samples::LET_IN, &framed(let_in::MAGIC, &legacy));
}

#[test]
fn release_writes_a_sessions_chats() {
    let legacy = samples::chats_record();
    let live: ChatsRecord = release_reads(&legacy);
    let home = ScratchHome::new();
    live.write(&locked(&home), &session()).unwrap();
    let file = session().folder().join("chats");
    release_wrote(&home, &file, samples::CHATS, &framed(chats_record::MAGIC, &legacy));
}

#[test]
fn release_writes_a_sessions_known_devices() {
    let legacy = samples::known();
    let live: Known = release_reads(&legacy);
    let home = ScratchHome::new();
    let locked = locked(&home);
    known_now(&locked, &session(), &live.chat, live.devices.clone()).unwrap();
    for accepted in &live.accepted {
        known_accepted(&locked, &session(), &accepted.chat, accepted.device).unwrap();
    }
    let file = session().folder().join("known");
    release_wrote(&home, &file, samples::KNOWN, &framed(known::MAGIC, &legacy));
}

#[test]
fn release_writes_what_a_home_cant_follow_for_every_reason() {
    for (golden_file, legacy) in samples::cannot_follow() {
        let live: CannotFollowMark = release_reads(&legacy);
        let home = ScratchHome::new();
        session().mark_cannot_follow(&locked(&home), &live).unwrap();
        let file = session().folder().join("cannot-follow");
        release_wrote(&home, &file, &golden_file, &framed(cannot_follow::MAGIC, &legacy));
    }
}

#[test]
fn release_writes_a_kept_chats_file() {
    let legacy = samples::kept();
    let live: Vec<Kept> = release_reads(&legacy);
    let home = ScratchHome::new();
    keep(&locked(&home), &session(), &CHAT, KeptAt::Item(ORDER), &live).unwrap();
    let file = session().kept().join(hex(&CHAT)).join(format!("{ORDER:020}"));
    release_wrote(&home, &file, samples::KEPT, &framed(kept::MAGIC, &legacy));
}

/// The client's stillborn message is private to its writer, so its
/// shape is read through what the reader tells of it, and its bytes
/// through the writer.
#[test]
fn release_writes_a_stillborn_message() {
    let legacy = samples::stillborn();
    let message: KeptMessage = release_reads(&legacy.message);
    let home = ScratchHome::new();
    let locked = locked(&home);
    let set_aside = [(CIPHERTEXT.to_vec(), message)];
    super::folder::kept_chat::stillborn::keep(&locked, &session(), SEQUENCE, &legacy.chat, &set_aside).unwrap();
    let told = super::folder::kept_chat::stillborn::unread(&locked, &session(), &|_| false).unwrap();
    let [told] = &told[..] else { panic!("one message kept") };
    let number =
        MessageNumber { chat: legacy.chat.clone(), sender: legacy.message.sender, counter: legacy.message.counter };
    let (sent_at, text, terminal) =
        (legacy.message.sent_at, legacy.message.text.clone(), legacy.message.terminal.clone());
    assert_eq!(told.entry.what, Happened::NotSent { number, sent_at, text, terminal });
    assert_eq!(told.sequence, SEQUENCE);
    let file = session().folder().join("stillborn").join(&told.name);
    release_wrote(&home, &file, samples::STILLBORN, &framed(stillborn::MAGIC, &legacy));
}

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

/// The client's own `R` reads legacy's encoding of `legacy` to the same
/// value, field by field, and encodes it back alike.
fn release_reads<L: Serialize, R: Serialize + DeserializeOwned>(legacy: &L) -> R {
    let bytes = postcard::to_stdvec(legacy).expect("encoding");
    let read: R = postcard::from_bytes(&bytes).expect("0.1.1 reads legacy's bytes");
    assert_eq!(shape(&read), shape(legacy), "0.1.1 reads legacy's bytes otherwise");
    assert_eq!(postcard::to_stdvec(&read).expect("encoding"), bytes, "0.1.1 encodes otherwise");
    read
}

/// The file `name` of `home`'s chat folder is legacy's whole `file`, and
/// the golden file `golden_file` (or, with `YORI_GOLDEN=write`, is
/// written as it).
fn release_wrote(home: &ScratchHome, name: &Path, golden_file: &str, file: &[u8]) {
    let written = written(home, name);
    assert_eq!(written, file, "{golden_file}: 0.1.1 writes otherwise");
    golden().check(golden_file, &written);
}

/// The file `name` of `home`'s chat folder is the golden file
/// `golden_file` (or, with `YORI_GOLDEN=write`, is written as it).
fn as_is(home: &ScratchHome, name: &Path, golden_file: &str) {
    golden().check(golden_file, &written(home, name));
}

fn written(home: &ScratchHome, name: &Path) -> Vec<u8> {
    let path = home.0.join("chat").join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

/// A value's serde shape: every field and variant by name, in order.
fn shape(value: &impl Serialize) -> String {
    serde_json::to_string(value).expect("a shape")
}

fn locked(home: &ScratchHome) -> Locked {
    ChatFolder::open(&home.0).unwrap().lock().unwrap()
}

fn session() -> SessionFiles {
    SessionFiles::of(&MACHINE, SESSION)
}
