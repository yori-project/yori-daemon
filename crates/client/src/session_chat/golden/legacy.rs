//! The chat folder's files as 0.1.1 keeps them (`golden/0.1.1/chat/`),
//! while a client still reads them: each kind's own reader reads each
//! golden file (for the chat's state and a session's chats, whose samples
//! hold two items 0.1.1 never wrote alike, with those bytes patched apart)
//! to what 0.1.1 meant (legacy's sample, field by field: the client's
//! types are laid out as legacy's are, so their `Debug` says the same, and
//! where this release groups what 0.1.1 listed, as grouped), and the file
//! is in this release's file major once it is read, before the client
//! answers anyone.

use super::{CHAT, CIPHERTEXT, ORDER, SEQUENCE, locked, put, session, written};
use crate::legacy::samples::{self, golden};
use crate::legacy::{self as frozen, cannot_follow, chat_state, chats_record, kept, known, let_in, stillborn};
use crate::session_chat::events::{Happened, MessageNumber};
use crate::session_chat::folder::chat::chat_state::ChatStates;
use crate::session_chat::folder::chat_file::FILE_MAJOR;
use crate::session_chat::folder::chat_folder::hex;
use crate::session_chat::folder::kept_chat::kept::read_kept;
use crate::session_chat::folder::kept_chat::stillborn as stillborn_messages;
use crate::session_chat::folder::sessions::chats_record::{CameIn, ChatEntry, ChatsRecord, How};
use crate::session_chat::folder::sessions::known::{Accepted, Known};
use crate::session_chat::folder::sessions::let_in::{DeviceLetIn, LetInFile, MachineLetIn};
use crate::session_chat::scratch::ScratchHome;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use yori_chat::MessageId;

#[test]
fn reads_a_chats_state_until_legacy_goes() {
    let home = ScratchHome::new();
    let file = state_file();
    put(&home, &file, &sealed_apart(golden().read(samples::CHAT_STATE)));
    let states = ChatStates::new(Arc::new(locked(&home)));
    let read = states.read(&CHAT, |state| format!("{state:?}")).unwrap();
    assert_eq!(read, Some(format!("{:?}", samples::chat_state_sealed_apart())), "read otherwise");
    in_this_major(&home, &file, chat_state::MAGIC);
}

/// 0.1.1's sample sets two messages aside under one ciphertext, which no
/// two seals share: this file major can't hold them, so it is damage, moved
/// aside whole, and the home starts afresh in that chat.
#[test]
fn a_chats_state_holding_one_ciphertext_twice_is_moved_aside_whole() {
    let home = ScratchHome::new();
    let file = state_file();
    let kept = golden().read(samples::CHAT_STATE);
    put(&home, &file, &kept);
    let states = ChatStates::new(Arc::new(locked(&home)));
    assert!(states.read(&CHAT, |_| ()).unwrap().is_none(), "nothing held of it");
    let aside = moved_aside(&home, &file);
    assert_eq!(written(&home, &aside), kept, "the only copy, as it was");
    let why = String::from_utf8(written(&home, &why_beside(&aside))).unwrap();
    assert!(why.contains("two items with key"), "{why}");
}

#[test]
fn reads_the_devices_let_in_until_legacy_goes() {
    let home = ScratchHome::new();
    put(&home, Path::new("let-in"), &golden().read(samples::LET_IN));
    let (read, _) = crate::session_chat::folder::sessions::let_in::read(&locked(&home)).unwrap();
    // 0.1.1's sample lets one device in on one machine both ways.
    let [one, every] = &samples::let_in()[..] else { panic!("one of each") };
    let (let_in::Sessions::One(session), let_in::Sessions::Every { except }) = (&one.sessions, &every.sessions) else {
        panic!("one into a session, one as an owner")
    };
    assert_eq!((one.machine, one.device), (every.machine, every.device));
    let device = DeviceLetIn { device: one.device, every: Some(except.clone()), sessions: vec![session.clone()] };
    assert_eq!(read, LetInFile { machines: vec![MachineLetIn { machine: one.machine, devices: vec![device] }] });
    in_this_major(&home, Path::new("let-in"), let_in::MAGIC);
}

#[test]
fn reads_a_sessions_chats_until_legacy_goes() {
    let home = ScratchHome::new();
    let file = session().folder().join("chats");
    put(&home, &file, &numbered_apart(golden().read(samples::CHATS)));
    let read = ChatsRecord::read(&locked(&home), &session()).unwrap();
    let legacy = samples::chats_record_numbered_apart();
    let entries: Vec<ChatEntry> = legacy.entries.into_iter().map(own_entry).collect();
    assert_eq!((read.entries(), read.chats_let_go()), (&entries[..], legacy.chats_let_go), "read otherwise");
    in_this_major(&home, &file, chats_record::MAGIC);
}

/// 0.1.1's sample numbers two times come into a chat alike, which no two
/// times are: this file major can't hold them, so it is damage, moved aside
/// whole.
#[test]
fn a_sessions_chats_numbering_two_times_alike_is_moved_aside_whole() {
    let home = ScratchHome::new();
    let file = session().folder().join("chats");
    let kept = golden().read(samples::CHATS);
    put(&home, &file, &kept);
    assert_eq!(ChatsRecord::read(&locked(&home), &session()).unwrap(), ChatsRecord::default());
    assert_eq!(written(&home, &moved_aside(&home, &file)), kept, "the only copy, as it was");
}

#[test]
fn reads_a_sessions_known_devices_until_legacy_goes() {
    let home = ScratchHome::new();
    let file = session().folder().join("known");
    put(&home, &file, &golden().read(samples::KNOWN));
    let read = Known::read(&locked(&home), &session()).unwrap();
    let legacy = samples::known();
    let mut accepted: Vec<Accepted> = Vec::new();
    for one in legacy.accepted {
        match accepted.iter_mut().find(|by_chat| by_chat.chat == one.chat) {
            Some(by_chat) => by_chat.devices.push(one.device),
            None => accepted.push(Accepted { chat: one.chat, devices: vec![one.device] }),
        }
    }
    assert_eq!(read, Known { chat: legacy.chat, devices: legacy.devices, accepted }, "read otherwise");
    in_this_major(&home, &file, known::MAGIC);
}

#[test]
fn reads_what_a_home_cant_follow_for_every_reason_until_legacy_goes() {
    for (golden_file, legacy) in samples::cannot_follow() {
        let home = ScratchHome::new();
        let file = session().folder().join("cannot-follow");
        put(&home, &file, &golden().read(&golden_file));
        let read = session().cannot_follow_mark(&locked(&home)).unwrap();
        assert_eq!(format!("{read:?}"), format!("{:?}", Some(legacy)), "{golden_file}: read otherwise");
        in_this_major(&home, &file, cannot_follow::MAGIC);
    }
}

#[test]
fn reads_a_kept_chats_file_until_legacy_goes() {
    let home = ScratchHome::new();
    let file = session().kept().join(hex(&CHAT)).join(format!("{ORDER:020}"));
    put(&home, &file, &golden().read(samples::KEPT));
    let read = read_kept(&locked(&home), &file).unwrap();
    assert_eq!(format!("{read:?}"), format!("{:?}", Some(samples::kept())), "read otherwise");
    in_this_major(&home, &file, kept::MAGIC);
}

#[test]
fn reads_a_stillborn_message_until_legacy_goes() {
    let home = ScratchHome::new();
    let legacy = samples::stillborn();
    let name = format!("{SEQUENCE:020}-g{}", hex(MessageId::of(CIPHERTEXT).as_bytes()));
    let file = session().folder().join("stillborn").join(&name);
    put(&home, &file, &golden().read(samples::STILLBORN));
    let told = stillborn_messages::unread(&locked(&home), &session(), &|_| false).unwrap();
    let [told] = &told[..] else { panic!("one message kept") };
    let number =
        MessageNumber { chat: legacy.chat.clone(), sender: legacy.message.sender, counter: legacy.message.counter };
    let (sent_at, text, terminal) = (legacy.message.sent_at, legacy.message.text, legacy.message.terminal);
    assert_eq!(told.entry.what, Happened::NotSent { number, sent_at, text, terminal });
    assert_eq!((told.sequence, &told.name), (SEQUENCE, &name));
    in_this_major(&home, &file, stillborn::MAGIC);
}

/// 0.1.1's golden chat state `file`, its second message set aside sealed
/// apart from the first: the last byte of its ciphertext, which the two
/// share, changed as [`samples::chat_state_sealed_apart`] changes it.
fn sealed_apart(mut file: Vec<u8>) -> Vec<u8> {
    let second = &samples::chat_state().unordered[1];
    let at = places_of(&file, &postcard::to_stdvec(second).unwrap());
    let [item] = at[..] else { panic!("the second message once: {at:?}") };
    // The item starts with its ciphertext, its length first.
    let ciphertext = postcard::to_stdvec(&second.ciphertext).unwrap();
    file[item + ciphertext.len() - 1] ^= 1;
    file
}

/// 0.1.1's golden record of a session's chats `file`, its first time come
/// into the chat numbered one before the second, which the two share, as
/// [`samples::chats_record_numbered_apart`] numbers it.
fn numbered_apart(mut file: Vec<u8>) -> Vec<u8> {
    let sequence = samples::chats_record().entries[0].came_in[0].sequence;
    let (shared, before) = (postcard::to_stdvec(&sequence).unwrap(), postcard::to_stdvec(&(sequence - 1)).unwrap());
    assert_eq!(shared.len(), before.len(), "encoded as long");
    let at = places_of(&file, &shared);
    let [first, _] = at[..] else { panic!("the number twice: {at:?}") };
    file[first..first + before.len()].copy_from_slice(&before);
    file
}

/// Where `bytes` are in `file`.
fn places_of(file: &[u8], bytes: &[u8]) -> Vec<usize> {
    file.windows(bytes.len()).enumerate().filter(|(_, at)| *at == bytes).map(|(place, _)| place).collect()
}

/// A legacy entry as the client's own, field by field.
fn own_entry(entry: frozen::chats_record::ChatEntry) -> ChatEntry {
    let how = |how| match how {
        frozen::chats_record::How::Opened => How::Opened,
        frozen::chats_record::How::Joined { by, machine_itself, accepted, order } => {
            How::Joined { by, machine_itself, accepted, order }
        }
    };
    let came_in = entry.came_in.into_iter().map(|came| CameIn { sequence: came.sequence, how: how(came.how) });
    ChatEntry {
        id: entry.id,
        epoch: entry.epoch,
        came_in: came_in.collect(),
        kept_came_in: Vec::new(),
        rejoins_let_go: entry.rejoins_let_go,
    }
}

fn state_file() -> PathBuf {
    Path::new("chats").join(hex(&CHAT)).join("state")
}

/// The file `name` of `home`'s chat folder is in this release's file major
/// now, under the kind's `magic`.
fn in_this_major(home: &ScratchHome, name: &Path, magic: &[u8; 8]) {
    let header = [&magic[..], &FILE_MAJOR.to_be_bytes()].concat();
    assert_eq!(written(home, name)[..header.len()], header, "{}: not written in this file major", name.display());
}

/// The copy of the file `name` moved aside, in `home`'s chat folder.
fn moved_aside(home: &ScratchHome, name: &Path) -> PathBuf {
    let folder = name.parent().unwrap();
    let names = std::fs::read_dir(home.0.join("chat").join(folder)).unwrap();
    let names: Vec<String> = names.map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    assert!(!names.iter().any(|found| Path::new(found) == name.file_name().unwrap()), "{names:?}");
    let of = name.file_name().unwrap().to_str().unwrap();
    let aside = names.iter().find(|found| found.starts_with(&format!("{of}.corrupt-")) && !found.ends_with(".why"));
    folder.join(aside.unwrap_or_else(|| panic!("moved aside: {names:?}")))
}

/// The note beside the copy `aside` saying why it was moved aside.
fn why_beside(aside: &Path) -> PathBuf {
    let mut why = aside.as_os_str().to_owned();
    why.push(".why");
    PathBuf::from(why)
}
