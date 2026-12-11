//! A chat the machine can't have back now waits ("At start,
//! damage a power loss leaves"), through the file interface's fake: files
//! that can't be read now leave the chat alone, told as `Waits`, never
//! moved aside, and had back once they read; a chat a power loss could
//! not have left (no `hot`, or a `hot` naming a cold file that isn't
//! there) is damage, moved aside.

use super::fake_disk::FakeDisk;
use super::room::{Device, Machine, ROOMY, SESSION};
use crate::chat_relay::disk::Disk as _;
use crate::worktrees::scratch::Scratch;
use bytes::Bytes;
use std::sync::Arc;
use yori_chat::Text;
use yori_proto::{ChatNow, ChatPost, ChatRefusal, ChatStanding, FileLeftAlone, LeftAlone, WhyWaits};

/// A chat Ana opened and said something in, on the fake disk, all of it
/// lasting.
fn chatting() -> (Machine, Arc<FakeDisk>, Device) {
    let scratch = Scratch::new();
    let disk = Arc::new(FakeDisk::new(&scratch.path().join("state")));
    let machine = Machine::in_home(scratch, disk.clone(), ROOMY);
    let mut ana = Device::opening(&machine, SESSION);
    ana.say(&machine, SESSION, "kept");
    disk.settle();
    (machine, disk, ana)
}

fn relayed_names(machine: &Machine, disk: &FakeDisk) -> Vec<String> {
    disk.names(machine.folder(SESSION).parent().unwrap())
}

#[test]
fn a_chat_whose_files_cant_be_read_now_waits_never_moved_aside_and_is_had_back_once_they_read() {
    let (machine, disk, mut ana) = chatting();
    let cold = machine.folder(SESSION).join("cold-0000000000000001");
    disk.unreadable(&cold, true);
    let machine = machine.restarted(ROOMY);
    let status = machine.look(SESSION, &ana.key).status;
    assert_eq!(status.chat, ChatNow::Waits { why: WhyWaits::Unreadable, waited: 0 }, "told as a status");
    let sent = ana.chat.as_mut().unwrap().send(Text::new("meanwhile").unwrap()).unwrap();
    let post = || ChatPost::ToChat(Bytes::from(sent.ciphertext.clone()));
    let refused = machine.relays.post(SESSION, &ana.key, post()).unwrap();
    assert_eq!(refused, Err(ChatRefusal::Waits { why: WhyWaits::Unreadable }));
    machine.relays.tend();
    assert!(relayed_names(&machine, &disk).iter().all(|name| !name.contains("corrupt")), "moved aside");
    // It reads again: had back at the next ask, and goes on.
    disk.unreadable(&cold, false);
    assert_eq!(machine.standing(SESSION, &ana.key), Some(ChatStanding::Inside));
    assert!(machine.relays.post(SESSION, &ana.key, post()).unwrap().is_ok());
}

#[test]
fn a_chat_whose_session_may_be_there_waits_for_a_newer_build_and_is_never_taken_for_gone() {
    let (machine, _disk, mut ana) = chatting();
    machine.session_may_be_there(SESSION);
    let newer = WhyWaits::NewerBuild;
    let look = machine.relays.look(SESSION, &ana.key, 0).unwrap().expect("not taken for ended");
    assert_eq!(look.status.chat, ChatNow::Waits { why: newer, waited: 0 }, "told as a status");
    let sent = ana.chat.as_mut().unwrap().send(Text::new("meanwhile").unwrap()).unwrap();
    let posted = machine.relays.post(SESSION, &ana.key, ChatPost::ToChat(Bytes::from(sent.ciphertext))).unwrap();
    assert_eq!(posted, Err(ChatRefusal::Waits { why: newer }));
    let opened = machine.relays.open(SESSION, ana.key, b"another chat's state").unwrap();
    assert_eq!(opened, Err(ChatRefusal::Waits { why: newer }));
    // One with no chat kept here: none is opened for it meanwhile.
    let other = SESSION + 1;
    machine.session_may_be_there(other);
    let look = machine.relays.look(other, &ana.key, 0).unwrap().expect("not taken for ended");
    assert_eq!(look.status.chat, ChatNow::Waits { why: newer, waited: 0 });
    let opened = machine.relays.open(other, ana.key, b"a new chat's state").unwrap();
    assert_eq!(opened, Err(ChatRefusal::Waits { why: newer }));
}

#[test]
fn a_chat_with_no_hot_file_or_one_naming_a_missing_cold_file_is_damage_moved_aside() {
    for missing in ["hot", "cold-0000000000000001"] {
        let (machine, disk, ana) = chatting();
        disk.remove(&machine.folder(SESSION).join(missing)).unwrap();
        disk.settle();
        let machine = machine.restarted(ROOMY);
        assert_eq!(machine.standing(SESSION, &ana.key), None, "{missing}: had back");
        assert!(relayed_names(&machine, &disk).iter().any(|name| name.contains(".corrupt-")), "{missing}: not aside");
        let logged = machine.logged.lock().unwrap().join("\n");
        let why = if missing == "hot" { "it has no hot file" } else { "which isn't there" };
        assert!(logged.contains(why) && logged.contains("moved aside"), "{missing}: {logged}");
    }
}

#[test]
fn a_hot_file_that_reads_whole_and_doesnt_decode_is_damage_moved_aside() {
    let (machine, disk, ana) = chatting();
    disk.put(&machine.folder(SESSION).join("hot"), b"yorichat\0\0\0\x01not a hot file");
    let machine = machine.restarted(ROOMY);
    assert_eq!(machine.standing(SESSION, &ana.key), None);
    assert!(relayed_names(&machine, &disk).iter().any(|name| name.contains(".corrupt-")));
}

#[test]
fn while_the_roles_cant_be_read_the_chat_waits_and_a_newer_builds_chat_waits_for_an_update() {
    let (machine, disk, ana) = chatting();
    let known = machine.roles.lock().unwrap().take();
    assert_eq!(machine.look(SESSION, &ana.key).status.chat, ChatNow::Waits { why: WhyWaits::Roles, waited: 0 });
    *machine.roles.lock().unwrap() = known;
    let hot = machine.folder(SESSION).join("hot");
    let crate::chat_relay::disk::Read::Bytes(mut newer) = disk.read(&hot, 1 << 20) else { panic!("no hot file") };
    newer[8..12].copy_from_slice(&3u32.to_be_bytes());
    disk.put(&hot, &newer);
    let machine = machine.restarted(ROOMY);
    assert_eq!(machine.look(SESSION, &ana.key).status.chat, ChatNow::Waits { why: WhyWaits::NewerBuild, waited: 0 });
}

#[test]
fn without_its_relay_keys_a_machine_tells_every_chat_waits_and_refuses_each_change_as_a_value() {
    let (machine, _disk, mut ana) = chatting();
    let made = Device::new(&machine, true).home_create_as(&machine, machine.next_chat_id(SESSION + 1));
    let machine = machine.restarted_without_its_device_key();
    let relay_keys = ChatNow::Waits { why: WhyWaits::RelayKeys, waited: 0 };
    // The chat kept, and a session with none: neither names a relay.
    assert_eq!(machine.look(SESSION, &ana.key).status.chat, relay_keys);
    assert_eq!(machine.look(SESSION + 1, &ana.key).status.chat, relay_keys);
    let sent = ana.chat.as_mut().unwrap().send(Text::new("meanwhile").unwrap()).unwrap();
    let post = ChatPost::ToChat(Bytes::from(sent.ciphertext));
    let refused = Err(ChatRefusal::Waits { why: WhyWaits::RelayKeys });
    assert_eq!(machine.relays.post(SESSION, &ana.key, post).unwrap().map(drop), refused);
    assert_eq!(machine.relays.open(SESSION + 1, ana.key, &made).unwrap(), refused);
    // Its keys back, the chat is had back as it was.
    let machine = machine.restarted(ROOMY);
    assert_eq!(machine.standing(SESSION, &ana.key), Some(ChatStanding::Inside));
}

#[test]
fn an_item_that_cant_be_read_now_leaves_the_chat_waiting_and_puts_nobody_behind() {
    let (machine, disk, ana) = chatting();
    let item = machine.folder(SESSION).join(format!("{:016x}.item", 1));
    disk.unreadable(&item, true);
    let machine = machine.restarted(ROOMY);
    assert_eq!(machine.look(SESSION, &ana.key).status.chat, ChatNow::Waits { why: WhyWaits::Unreadable, waited: 0 });
    disk.unreadable(&item, false);
    assert_eq!(machine.standing(SESSION, &ana.key), Some(ChatStanding::Inside), "behind for a passing error");
    assert_eq!(machine.look(SESSION, &ana.key).items.len(), 1, "the item is still held");
}

#[test]
fn what_a_write_that_died_left_and_cant_be_removed_at_start_is_said() {
    let (machine, disk, ana) = chatting();
    let stale = machine.folder(SESSION).join("cold-0000000000000009");
    disk.put(&stale, b"left by a write that died");
    let refused = stale.clone();
    disk.fail(super::fake_disk::Failing::When(Box::new(
        move |op| matches!(op, super::fake_disk::Op::Remove(path) if *path == refused),
    )));
    let machine = machine.restarted(ROOMY);
    let logged = machine.logged.lock().unwrap().join("\n");
    assert!(logged.contains("couldn't be deleted") && logged.contains("cold-0000000000000009"), "{logged}");
    assert_eq!(machine.standing(SESSION, &ana.key), Some(ChatStanding::Inside), "the chat is had back all the same");
}

#[test]
fn a_chat_had_back_with_a_device_held_back_wakes_whoever_waits_for_the_next_hold_to_end() {
    use futures_util::FutureExt as _;
    let (machine, disk, mut ana) = chatting();
    let mut ben = Device::new(&machine, false);
    ana.let_in(&machine, SESSION, &mut ben);
    machine.report(&ben.key, machine.epoch(SESSION), yori_proto::CannotFollow::NoState).unwrap();
    disk.settle();
    let names = disk.names(&machine.folder(SESSION));
    let cold = machine.folder(SESSION).join(names.iter().find(|name| name.starts_with("cold-")).unwrap());
    disk.unreadable(&cold, true);
    let machine = machine.restarted(ROOMY);
    let news = machine.relays.hold_news();
    assert!(machine.look(SESSION, &ana.key).status.open().is_none(), "had back while it can't be read");
    assert!(news.notified().now_or_never().is_none(), "told of a hold before any was known");
    // It reads again: had back at the next ask, Ben's hold with it.
    disk.unreadable(&cold, false);
    assert_eq!(machine.standing(SESSION, &ben.key), Some(ChatStanding::Behind));
    assert!(news.notified().now_or_never().is_some(), "whoever waits for the next hold to end wasn't told");
}

/// A chat left alone at start that a later read finds a later release's
/// changes the files not read, and so does its session ending; a read
/// that finds it as it was, and the end of a session whose chat was had
/// back, change nothing.
#[test]
fn the_files_not_read_change_only_as_a_chat_turns_out_a_later_releases_or_goes() {
    let (machine, disk, ana) = chatting();
    let (hot, cold) = (machine.folder(SESSION).join("hot"), machine.folder(SESSION).join("cold-0000000000000001"));
    let other = SESSION + 1;
    Device::opening(&machine, other);
    disk.settle();
    disk.unreadable(&cold, true);
    let machine = machine.restarted(ROOMY);
    let mut changes = machine.relays.files_changes();
    machine.look(SESSION, &ana.key);
    assert!(!changes.has_changed().unwrap(), "read again as it was");
    assert_eq!(machine.relays.left_alone(), []);

    let crate::chat_relay::disk::Read::Bytes(mut newer) = disk.read(&hot, 1 << 20) else { panic!("no hot file") };
    newer[8..12].copy_from_slice(&3u32.to_be_bytes());
    disk.put(&hot, &newer);
    disk.unreadable(&cold, false);
    machine.look(SESSION, &ana.key);
    assert!(changes.has_changed().unwrap(), "a later release's at a later read");
    changes.borrow_and_update();
    let later = FileLeftAlone { kind: "chat-relay-hot".into(), why: LeftAlone::NewerMajor(3) };
    assert_eq!(machine.relays.left_alone(), [later]);

    machine.session_ends(SESSION);
    assert!(changes.has_changed().unwrap(), "gone with its session");
    changes.borrow_and_update();
    assert_eq!(machine.relays.left_alone(), []);

    machine.session_ends(other);
    assert!(!changes.has_changed().unwrap(), "a chat had back goes without changing them");
}
