//! The chat folder's files as a later release of this file major may write
//! them, made from this release's golden files (`golden/0.1.2/chat/`) with
//! what that release could add: fields this release doesn't know, and
//! items of a case it doesn't know. Each kind's own writer writes them back
//! as they were around what it changes, and never uses a number such an
//! item holds. A file needing a feature this release lacks, or of a later
//! major, is refused in words and left as it is.

use super::{ANA, BEN, CHAT, CIPHERTEXT, MACHINE, ORDER, SEQUENCE, locked, put, session, this_release, written};
use crate::SessionId;
use crate::chat::CannotFollow;
use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat::chat_state::ChatStates;
use crate::session_chat::folder::chat_file::FILE_MAJOR;
use crate::session_chat::folder::chat_folder::hex;
use crate::session_chat::folder::kept_chat::kept::{Kept, KeptAt, KeptMessage, keep};
use crate::session_chat::folder::kept_chat::restart_lines::restart_of;
use crate::session_chat::folder::kept_chat::stillborn;
use crate::session_chat::folder::sessions::chats_record::{ChatsRecord, record_opened};
use crate::session_chat::folder::sessions::known::{Known, known_accepted};
use crate::session_chat::folder::sessions::let_in::{self, LetIn};
use crate::session_chat::folder::sessions::session_files::CannotFollowMark;
use crate::session_chat::scratch::ScratchHome;
use crate::session_chat::status::{LetInBy, Restart};
use prost::encoding::{WireType, encode_key, encode_varint};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use yori_chat::MessageId;

/// A machine, and a chat, none of the golden files names.
const THIRD_MACHINE: [u8; 32] = [9; 32];
const THIRD_CHAT: [u8; 32] = [4; 32];
/// The field a later release added, in whichever message it is.
const LATER_FIELD: u32 = 15;
/// A `oneof` case a later release added, in whichever `oneof` it is.
const LATER_CASE: u32 = 3;
/// The size of a file's header: its magic and file major.
const HEADER: usize = 12;

#[test]
fn a_chats_state_keeps_what_a_later_release_added() {
    let home = ScratchHome::new();
    let file = Path::new("chats").join(hex(&CHAT)).join("state");
    // A message set aside to be posted a way this release doesn't know.
    let unordered = [field(1, b"sealed by a later release"), field(5, &field(LATER_CASE, b""))].concat();
    let added = [field(6, &unordered), later("on the state")];
    put(&home, &file, &with_added("chat/chat-state.bin", &added));
    let states = ChatStates::new(Arc::new(locked(&home)));
    states.change(&CHAT, |state| state.taken += 1).unwrap();
    states.flush().unwrap();
    drop(states);
    let taken = ChatStates::new(Arc::new(locked(&home))).read(&CHAT, |state| state.taken).unwrap();
    assert_eq!(taken, Some(42), "changed");
    carries(&home, &file, &added);
}

#[test]
fn the_devices_let_in_keep_what_a_later_release_added() {
    let home = ScratchHome::new();
    let device = [field(1, &ANA), field(3, b"#1"), later("on the device")].concat();
    let machine = [field(1, &THIRD_MACHINE), field(2, &device)].concat();
    put(&home, Path::new("let-in"), &with_added("chat/chat-let-in.bin", &[field(2, &machine), later("on the file")]));
    let_in::let_in(&home.0, LetIn::into_session(THIRD_MACHINE, &SessionId::new("#2"), ANA)).unwrap();
    let (read, _) = let_in::read(&locked(&home)).unwrap();
    let third = read.machines.iter().find(|machine| machine.machine == THIRD_MACHINE).unwrap();
    assert_eq!(third.devices[0].sessions, ["#1", "#2"], "let in");
    carries(&home, Path::new("let-in"), &[later("on the device"), later("on the file")]);
}

/// A time come into a chat a way this release doesn't know is kept, and
/// its number is never given again.
#[test]
fn a_sessions_chats_keep_what_a_later_release_added_and_never_reuse_its_numbers() {
    let home = ScratchHome::new();
    let file = session().folder().join("chats");
    let came_in = |sequence: u8, how: &[u8]| [field_varint(1, sequence), field(2, how)].concat();
    let later_came_in = came_in(9, &field(LATER_CASE, b""));
    let entry = [field(1, &THIRD_CHAT), field(3, &came_in(8, &field(1, b""))), field(3, &later_came_in)].concat();
    put(&home, &file, &with_added("chat/chat-chats.bin", &[field(2, &entry), later("on the record")]));
    record_opened(&locked(&home), &session(), &[3; 32], 0).unwrap();
    let read = ChatsRecord::read(&locked(&home), &session()).unwrap();
    let opened = read.entries().iter().find(|entry| entry.id == [3; 32]).unwrap();
    assert_eq!(opened.came_in[0].sequence, 10, "past the number the later release gave");
    carries(&home, &file, &[later_came_in, later("on the record")]);
}

/// Who let this home into a chat last is unknown when a later release
/// recorded it: the restart says no device rather than an earlier one.
#[test]
fn a_rejoin_a_later_release_recorded_is_never_said_as_an_earlier_ones() {
    let home = ScratchHome::new();
    let file = session().folder().join("chats");
    let came_in = |sequence: u8, how: &[u8]| [field_varint(1, sequence), field(2, how)].concat();
    let entry =
        [field(1, &THIRD_CHAT), field(3, &came_in(8, &field(1, b""))), field(3, &came_in(9, &field(LATER_CASE, b"")))];
    put(&home, &file, &with_added("chat/chat-chats.bin", &[field(2, &entry.concat())]));
    let record = ChatsRecord::read(&locked(&home), &session()).unwrap();
    assert_eq!(restart_of(&record, Some(&THIRD_CHAT)), None);
    let golden_rejoin = Some(Restart::LetIn(LetInBy::TheMachine));
    assert_eq!(restart_of(&record, Some(&[6; 32])), golden_rejoin, "the golden file's own second chat");
}

/// A mark rewritten for the same chat keeps what a later release added to
/// it; one for another chat is a new mark, carrying nothing of it.
#[test]
fn what_a_home_cant_follow_keeps_what_a_later_release_added_while_it_names_the_same_chat() {
    let home = ScratchHome::new();
    let file = session().folder().join("cannot-follow");
    put(&home, &file, &with_added("chat/chat-cannot-follow/Commit.bin", &[later("on the mark")]));
    let mark =
        |chat: [u8; 32]| CannotFollowMark { chat: chat.to_vec(), epoch: 6, why: CannotFollow::Missed, at: ORDER };
    session().mark_cannot_follow(&locked(&home), &mark(CHAT)).unwrap();
    assert_eq!(session().cannot_follow_mark(&locked(&home)).unwrap(), Some(mark(CHAT)), "rewritten");
    carries(&home, &file, &[later("on the mark")]);
    session().mark_cannot_follow(&locked(&home), &mark(THIRD_CHAT)).unwrap();
    let file = written(&home, &file);
    assert!(!file.windows(later("on the mark").len()).any(|at| at == later("on the mark")), "carried to another chat");
}

#[test]
fn a_sessions_known_devices_keep_what_a_later_release_added() {
    let home = ScratchHome::new();
    let file = session().folder().join("known");
    let accepted = [field(1, &THIRD_CHAT), field(2, &ANA), later("on the chat's accepted")].concat();
    put(&home, &file, &with_added("chat/chat-known.bin", &[field(4, &accepted), later("on the file")]));
    known_accepted(&locked(&home), &session(), &THIRD_CHAT, BEN).unwrap();
    let read = Known::read(&locked(&home), &session()).unwrap();
    assert!(read.accepted(&THIRD_CHAT, &BEN), "accepted");
    carries(&home, &file, &[later("on the chat's accepted"), later("on the file")]);
}

/// Each kind's file needing a feature this release lacks, then of a later
/// major: what it is asked to do is refused in words, and the file is as
/// it was.
#[test]
fn a_file_needing_a_later_feature_or_of_a_later_major_is_refused_and_left_as_it_is() {
    for kind in kinds() {
        let needing = with_added(kind.golden_file, &[field(1, b"a-later-feature")]);
        let mut later_major = this_release().read(kind.golden_file);
        later_major[8..HEADER].copy_from_slice(&(FILE_MAJOR + 1).to_be_bytes());
        for file in [needing, later_major] {
            let home = ScratchHome::new();
            put(&home, &kind.name, &file);
            let Err(Failure::Folder(why)) = (kind.asked)(&home) else { panic!("{}: not refused", kind.golden_file) };
            assert!(why.contains("written by a later release"), "{}: {why}", kind.golden_file);
            assert_eq!(written(&home, &kind.name), file, "{}: written over", kind.golden_file);
        }
    }
}

/// A kind of file: its golden file, where it lives, and something asked
/// of the home that reads or writes it there.
struct FileKind {
    golden_file: &'static str,
    name: PathBuf,
    asked: fn(&ScratchHome) -> Result<(), Failure>,
}

fn kinds() -> Vec<FileKind> {
    let stillborn_name = format!("{SEQUENCE:020}-g{}", hex(MessageId::of(CIPHERTEXT).as_bytes()));
    vec![
        FileKind {
            golden_file: "chat/chat-state.bin",
            name: Path::new("chats").join(hex(&CHAT)).join("state"),
            asked: |home| ChatStates::new(Arc::new(locked(home))).read(&CHAT, |_| ()).map(drop),
        },
        FileKind {
            golden_file: "chat/chat-let-in.bin",
            name: PathBuf::from("let-in"),
            asked: |home| let_in::let_in(&home.0, LetIn::as_owner(MACHINE, BEN)),
        },
        FileKind {
            golden_file: "chat/chat-chats.bin",
            name: session().folder().join("chats"),
            asked: |home| record_opened(&locked(home), &session(), &THIRD_CHAT, 0),
        },
        FileKind {
            golden_file: "chat/chat-known.bin",
            name: session().folder().join("known"),
            asked: |home| known_accepted(&locked(home), &session(), &CHAT, BEN),
        },
        FileKind {
            golden_file: "chat/chat-cannot-follow/Commit.bin",
            name: session().folder().join("cannot-follow"),
            asked: |home| {
                let mark = CannotFollowMark { chat: CHAT.to_vec(), epoch: 1, why: CannotFollow::Missed, at: 2 };
                session().mark_cannot_follow(&locked(home), &mark)
            },
        },
        FileKind {
            golden_file: "chat/chat-kept.bin",
            name: session().kept().join(hex(&CHAT)).join(format!("{ORDER:020}")),
            asked: |home| keep(&locked(home), &session(), &CHAT, KeptAt::Item(ORDER), &[said()]),
        },
        FileKind {
            golden_file: "chat/chat-stillborn.bin",
            name: session().folder().join("stillborn").join(stillborn_name),
            asked: |home| {
                let Kept::Message { message, .. } = said() else { unreachable!("said") };
                stillborn::keep(&locked(home), &session(), SEQUENCE, &CHAT, &[(CIPHERTEXT.to_vec(), message)])
            },
        },
    ]
}

fn said() -> Kept {
    let message = KeptMessage {
        sender: ANA,
        sent_at: 1,
        counter: 2,
        text: "hello".to_string(),
        terminal: None,
        signed: b"signed".to_vec(),
    };
    Kept::Message { order: ORDER, at: 3, message }
}

/// The golden file `golden_file` with the fields `added` after its own: as
/// a later release writes it, which may put a list's items and fields in
/// any order.
fn with_added(golden_file: &str, added: &[Vec<u8>]) -> Vec<u8> {
    [this_release().read(golden_file), added.concat()].concat()
}

/// The file `name` of `home`'s chat folder holds each of `fields` whole.
fn carries(home: &ScratchHome, name: &Path, fields: &[Vec<u8>]) {
    let file = written(home, name);
    assert_eq!(file[8..HEADER], FILE_MAJOR.to_be_bytes(), "{}: in this file major", name.display());
    for field in fields {
        assert!(file.windows(field.len()).any(|at| at == &field[..]), "{}: {field:02x?} let go", name.display());
    }
}

/// A field a later release added, holding `what`.
fn later(what: &str) -> Vec<u8> {
    field(LATER_FIELD, what.as_bytes())
}

/// The field `number` holding `bytes`, as Protocol Buffers encode it.
fn field(number: u32, bytes: &[u8]) -> Vec<u8> {
    let mut field = Vec::new();
    encode_key(number, WireType::LengthDelimited, &mut field);
    encode_varint(bytes.len() as u64, &mut field);
    field.extend(bytes);
    field
}

/// The field `number` holding the number `value`.
fn field_varint(number: u32, value: u8) -> Vec<u8> {
    let mut field = Vec::new();
    encode_key(number, WireType::Varint, &mut field);
    encode_varint(value.into(), &mut field);
    field
}
