//! The chat folder's files in this release's file major
//! (`golden/0.1.2/chat/`): each kind's own writer writes an example, every
//! part of it set somewhere and every variant of every enum in it, as its
//! golden file (`release_writes_*`), and each kind's own reader reads each
//! golden file to its example (`reads_*`). Every later release of the
//! major keeps the reading ones.

use super::{
    ANA, BEN, CAL, CHAT, CIPHERTEXT, DEE, MACHINE, ORDER, SEQUENCE, locked, put, session, this_release, written,
};
use crate::chat::CannotFollow;
use crate::session_chat::events::{Happened, MessageNumber};
use crate::session_chat::folder::chat::chat_state::{
    Adding, ChatState, ChatStates, Fetched, JoinedBy, Posting, Unordered, WaitingChange,
};
use crate::session_chat::folder::chat_folder::hex;
use crate::session_chat::folder::clients::ClientId;
use crate::session_chat::folder::kept_chat::kept::{Kept, KeptAt, KeptHole, KeptMessage, KeptRemover, keep, read_kept};
use crate::session_chat::folder::kept_chat::stillborn;
use crate::session_chat::folder::sessions::chats_record::{ChatsRecord, How, record_joined, record_opened};
use crate::session_chat::folder::sessions::known::{Accepted, Known, known_accepted, known_now};
use crate::session_chat::folder::sessions::let_in::{self, DeviceLetIn, LetIn, LetInFile, MachineLetIn};
use crate::session_chat::folder::sessions::session_files::CannotFollowMark;
use crate::session_chat::scratch::ScratchHome;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use yori_chat::MessageId;
use yori_chat::store::{GroupState, GroupStateStorage as _};
use zeroize::Zeroizing;

/// Another machine, and another chat.
const OTHER_MACHINE: [u8; 32] = [8; 32];
const OTHER_CHAT: [u8; 32] = [6; 32];

#[test]
fn release_writes_a_chats_state() {
    let home = ScratchHome::new();
    states_holding_the_example(&home).flush().unwrap();
    release_writes(&home, &state_file(), "chat/chat-state.bin");
}

#[test]
fn reads_a_chats_state_of_its_file_major() {
    let held = |states: ChatStates| states.read(&CHAT, |state| format!("{state:?}")).unwrap();
    let read = reads("chat/chat-state.bin", &state_file(), |home| held(ChatStates::new(Arc::new(locked(home)))));
    assert_eq!(read, held(states_holding_the_example(&ScratchHome::new())));
}

#[test]
fn release_writes_the_devices_let_in() {
    let home = ScratchHome::new();
    let_in::let_in(&home.0, LetIn::into_session(MACHINE, &crate::SessionId::new("#1"), ANA)).unwrap();
    let_in::let_in(&home.0, LetIn::as_owner(MACHINE, BEN)).unwrap();
    let_in::forget(&locked(&home), &MACHINE, "#4", &BEN).unwrap();
    let_in::let_in(&home.0, LetIn::into_session(OTHER_MACHINE, &crate::SessionId::new("#2"), ANA)).unwrap();
    release_writes(&home, Path::new("let-in"), "chat/chat-let-in.bin");
}

#[test]
fn reads_the_devices_let_in_of_its_file_major() {
    let read = reads("chat/chat-let-in.bin", Path::new("let-in"), |home| let_in::read(&locked(home)).unwrap().0);
    let device = |device, every: Option<&str>, sessions: &[&str]| DeviceLetIn {
        device,
        every: every.map(|except| vec![except.to_string()]),
        sessions: sessions.iter().map(|session| session.to_string()).collect(),
    };
    let machines = vec![
        MachineLetIn { machine: MACHINE, devices: vec![device(ANA, None, &["#1"]), device(BEN, Some("#4"), &[])] },
        MachineLetIn { machine: OTHER_MACHINE, devices: vec![device(ANA, None, &["#2"])] },
    ];
    assert_eq!(read, LetInFile { machines });
}

/// Each way of coming into a chat: opened, then joined twice.
const FIRST_JOIN: How = How::Joined { by: ANA, machine_itself: false, accepted: true, order: 9 };
const SECOND_JOIN: How = How::Joined { by: BEN, machine_itself: true, accepted: false, order: 12 };

#[test]
fn release_writes_a_sessions_chats() {
    let home = ScratchHome::new();
    let locked_home = locked(&home);
    record_opened(&locked_home, &session(), &CHAT, 0).unwrap();
    record_joined(&locked_home, &session(), (&CHAT, 4), FIRST_JOIN).unwrap();
    record_joined(&locked_home, &session(), (&OTHER_CHAT, 2), SECOND_JOIN).unwrap();
    release_writes(&home, &session().folder().join("chats"), "chat/chat-chats.bin");
}

#[test]
fn reads_a_sessions_chats_of_its_file_major() {
    let file = session().folder().join("chats");
    let read = reads("chat/chat-chats.bin", &file, |home| ChatsRecord::read(&locked(home), &session()).unwrap());
    let mut example = ChatsRecord::default();
    example.opened(&CHAT, 0);
    example.joined(&CHAT, 4, FIRST_JOIN).unwrap();
    example.joined(&OTHER_CHAT, 2, SECOND_JOIN).unwrap();
    assert_eq!(read, example);
}

#[test]
fn release_writes_a_sessions_known_devices() {
    let home = ScratchHome::new();
    let locked_home = locked(&home);
    known_now(&locked_home, &session(), &CHAT, vec![ANA, BEN]).unwrap();
    known_accepted(&locked_home, &session(), &CHAT, CAL).unwrap();
    known_accepted(&locked_home, &session(), &OTHER_CHAT, DEE).unwrap();
    release_writes(&home, &session().folder().join("known"), "chat/chat-known.bin");
}

#[test]
fn reads_a_sessions_known_devices_of_its_file_major() {
    let file = session().folder().join("known");
    let read = reads("chat/chat-known.bin", &file, |home| Known::read(&locked(home), &session()).unwrap());
    let accepted = vec![
        Accepted { chat: CHAT.to_vec(), devices: vec![CAL] },
        Accepted { chat: OTHER_CHAT.to_vec(), devices: vec![DEE] },
    ];
    assert_eq!(read, Known { chat: CHAT.to_vec(), devices: vec![ANA, BEN], accepted });
}

#[test]
fn release_writes_what_a_home_cant_follow_for_every_reason() {
    for (golden_file, mark) in cannot_follow_examples() {
        let home = ScratchHome::new();
        session().mark_cannot_follow(&locked(&home), &mark).unwrap();
        release_writes(&home, &session().folder().join("cannot-follow"), &golden_file);
    }
}

#[test]
fn reads_what_a_home_cant_follow_for_every_reason_of_its_file_major() {
    for (golden_file, mark) in cannot_follow_examples() {
        let file = session().folder().join("cannot-follow");
        let read = reads(&golden_file, &file, |home| session().cannot_follow_mark(&locked(home)).unwrap());
        assert_eq!(read, Some(mark), "{golden_file}");
    }
}

#[test]
fn release_writes_a_kept_chats_file() {
    let home = ScratchHome::new();
    keep(&locked(&home), &session(), &CHAT, KeptAt::Item(ORDER), &kept_example()).unwrap();
    release_writes(&home, &kept_file(), "chat/chat-kept.bin");
}

#[test]
fn reads_a_kept_chats_file_of_its_file_major() {
    let read = reads("chat/chat-kept.bin", &kept_file(), |home| read_kept(&locked(home), &kept_file()).unwrap());
    assert_eq!(read, Some(kept_example()));
}

#[test]
fn release_writes_a_stillborn_message() {
    let home = ScratchHome::new();
    let set_aside = [(CIPHERTEXT.to_vec(), stillborn_example())];
    stillborn::keep(&locked(&home), &session(), SEQUENCE, &OTHER_CHAT, &set_aside).unwrap();
    release_writes(&home, &stillborn_file(), "chat/chat-stillborn.bin");
}

#[test]
fn reads_a_stillborn_message_of_its_file_major() {
    let told = reads("chat/chat-stillborn.bin", &stillborn_file(), |home| {
        stillborn::unread(&locked(home), &session(), &|_| false).unwrap()
    });
    let [told] = &told[..] else { panic!("one message kept") };
    let message = stillborn_example();
    let number = MessageNumber { chat: OTHER_CHAT.to_vec(), sender: message.sender, counter: message.counter };
    let what = Happened::NotSent { number, sent_at: message.sent_at, text: message.text, terminal: message.terminal };
    let name = stillborn_file().file_name().unwrap().to_str().unwrap().to_string();
    assert_eq!((&told.entry.what, told.sequence, &told.name), (&what, SEQUENCE, &name));
}

/// The file `name` that `home`'s chat folder holds is the golden file
/// `golden_file` (or, with `YORI_GOLDEN=write`, is written as it).
fn release_writes(home: &ScratchHome, name: &Path, golden_file: &str) {
    this_release().check(golden_file, &written(home, name));
}

/// What `read` reads of a home holding the golden file `golden_file` as
/// the file `name` of its chat folder.
fn reads<R>(golden_file: &str, name: &Path, read: impl Fn(&ScratchHome) -> R) -> R {
    let home = ScratchHome::new();
    put(&home, name, &this_release().read(golden_file));
    read(&home)
}

fn state_file() -> PathBuf {
    Path::new("chats").join(hex(&CHAT)).join("state")
}

fn kept_file() -> PathBuf {
    session().kept().join(hex(&CHAT)).join(format!("{ORDER:020}"))
}

fn stillborn_file() -> PathBuf {
    let name = format!("{SEQUENCE:020}-g{}", hex(MessageId::of(CIPHERTEXT).as_bytes()));
    session().folder().join("stillborn").join(name)
}

/// The chats of `home`, holding the example state in memory, not yet
/// written.
fn states_holding_the_example(home: &ScratchHome) -> ChatStates {
    let states = ChatStates::new(Arc::new(locked(home)));
    let made = GroupState { id: CHAT.to_vec(), data: Zeroizing::new(b"the chat library's state".to_vec()) };
    states.clone().write(made, Vec::new(), Vec::new()).unwrap();
    states.change(&CHAT, state_example).unwrap();
    states
}

/// What a home can't follow, for each reason, with its golden file.
fn cannot_follow_examples() -> Vec<(String, CannotFollowMark)> {
    let reasons = [CannotFollow::Commit, CannotFollow::Missed, CannotFollow::NoState, CannotFollow::Welcome];
    let example = |why| {
        (
            format!("chat/chat-cannot-follow/{why:?}.bin"),
            CannotFollowMark { chat: CHAT.to_vec(), epoch: 6, why, at: ORDER },
        )
    };
    reasons.into_iter().map(example).collect()
}

fn stillborn_example() -> KeptMessage {
    message(CAL, 4, Some("build"))
}

/// A chat's state with every part set: its two messages set aside, one
/// for each way of posting.
fn state_example(state: &mut ChatState) {
    let unordered = |ciphertext: &[u8], epoch, by, posting| Unordered {
        ciphertext: ciphertext.to_vec(),
        message: [b"signed: ", ciphertext].concat(),
        epoch,
        by: ClientId::for_tests(by),
        posting,
    };
    state.taken = 41;
    state.joined = Some(JoinedBy { order: 7, added_by: ANA, gathering: true });
    state.opened = true;
    state.unordered = vec![
        unordered(b"sealed once", 3, 1, Posting::AsSealed),
        unordered(b"sealed again", 4, 2, Posting::SealAgain { relay_epoch: 5 }),
    ];
    state.change = Some(WaitingChange { epoch: 4, commit: b"commit".to_vec(), welcome: Some(b"welcome".to_vec()) });
    let passing = Some(vec![b"piece one".to_vec(), b"piece two".to_vec()]);
    state.adding = Some(Adding { device: BEN, key_package: b"ben's package".to_vec(), passing, added_at: Some(40) });
    state.asked = true;
    state.fetched = vec![Fetched { device: CAL, key_package: b"cal's package".to_vec() }];
    state.removing = Some(DEE);
}

/// Each thing kept, a device taken out by each kind of remover, and a
/// history with two messages and two holes.
fn kept_example() -> Vec<Kept> {
    let left = |by| Kept::Left { order: ORDER, at: 2_000, device: DEE, by };
    let holes = vec![KeptHole { sender: ANA, after: 1, missing: 2 }, KeptHole { sender: BEN, after: 5, missing: 1 }];
    vec![
        Kept::Message { order: ORDER, at: 1_000, message: message(ANA, 7, None) },
        Kept::Joined { order: ORDER, at: 2_000, device: CAL, added_by: ANA },
        left(KeptRemover::Machine),
        left(KeptRemover::Device(BEN)),
        left(KeptRemover::Newcomer),
        Kept::History { added_by: ANA, messages: vec![message(ANA, 1, None), message(BEN, 5, Some("tests"))], holes },
        Kept::NotSent { after: ORDER, message: message(CAL, 2, None) },
        Kept::MaybeNotSent { after: ORDER, message: message(CAL, 3, Some("build")) },
    ]
}

fn message(sender: [u8; 32], counter: u64, terminal: Option<&str>) -> KeptMessage {
    KeptMessage {
        sender,
        sent_at: 1_794_873_600_000 + counter,
        counter,
        text: format!("message {counter}"),
        terminal: terminal.map(str::to_string),
        signed: format!("signed message {counter}").into_bytes(),
    }
}
