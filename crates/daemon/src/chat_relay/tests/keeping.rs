//! What the relay holds and keeps: for 30 days and within its bounds, written
//! before it is answered, back from its files as it was kept.

use super::room::{DAY, Device, Machine, ROOMY, SESSION, orders};
use crate::chat_relay::{Bounds, store};
use bytes::Bytes;
use std::os::unix::fs::PermissionsExt as _;
use yori_chat::{ProposedChange, Proposer, Received};
use yori_proto::chat::{MAX_KEY_PACKAGE, MAX_KEY_PACKAGES};
use yori_proto::{ChatDevice, ChatPost, ChatRefusal, ChatStanding};

/// Ana opened the chat and let Ben in; both took everything so far.
fn two(machine: &Machine) -> (Device, Device) {
    let mut ana = Device::opening(machine, SESSION);
    let mut ben = Device::new(machine, false);
    ana.let_in(machine, SESSION, &mut ben);
    (ana, ben)
}

/// Whether `took` holds the relay's request to remove `device`.
fn asked_out(took: &[Received], device: &Device) -> bool {
    took.iter().any(|received| {
        matches!(received, Received::Proposal(p) if p.by == Proposer::Relay
            && matches!(&p.change, ProposedChange::Remove(removed) if *removed.device().as_bytes() == device.key))
    })
}

#[test]
fn what_is_held_goes_30_days_on_and_the_device_that_never_took_it_is_behind_and_asked_out() {
    let machine = Machine::new(ROOMY);
    let (mut ana, ben) = two(&machine);
    let first = ana.say(&machine, SESSION, "held a month");
    machine.clock.advance(29 * DAY);
    let second = ana.say(&machine, SESSION, "held a day");
    ana.take_all(&machine, SESSION);
    machine.relays.tend();
    assert_eq!(orders(&machine.look(SESSION, &ben.key)), [first, second]);

    machine.clock.advance(DAY);
    machine.relays.tend();
    assert_eq!(orders(&machine.look(SESSION, &ben.key)), [] as [u64; 0], "behind: owed nothing more");
    assert_eq!(machine.standing(SESSION, &ben.key), Some(ChatStanding::Behind));
    // The relay asks the chat to remove him, as for
    // a lost role, and the removal Ana commits is taken.
    assert!(asked_out(&ana.take_all(&machine, SESSION), &ben));
    assert!(ana.commit(&machine, SESSION).is_ok());
    assert_eq!(machine.standing(SESSION, &ben.key), Some(ChatStanding::Outside { key_packages: 0 }));
    // He is passed nothing of it: he couldn't read it. Where he stands
    // is what tells his client to start afresh.
    assert_eq!(orders(&machine.look(SESSION, &ben.key)), [] as [u64; 0]);
}

#[test]
fn what_a_device_took_in_time_is_let_go_of_and_it_is_never_behind() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::opening(&machine, SESSION);
    ana.say(&machine, SESSION, "taken");
    ana.take_all(&machine, SESSION);
    assert_eq!(machine.files(SESSION), ["cold-0000000000000001", "hot"], "no item held");
    machine.clock.advance(31 * DAY);
    machine.relays.tend();
    assert_eq!(machine.standing(SESSION, &ana.key), Some(ChatStanding::Inside));
}

#[test]
fn past_a_chats_bound_its_oldest_item_goes() {
    let machine = Machine::new(Bounds { chat_items: 3, ..ROOMY });
    let (mut ana, ben) = two(&machine);
    let said: Vec<u64> = (0..3).map(|n| ana.say(&machine, SESSION, &format!("message {n}"))).collect();
    ana.take_all(&machine, SESSION);
    assert_eq!(orders(&machine.look(SESSION, &ben.key)), said);
    ana.say(&machine, SESSION, "one too many");
    assert_eq!(machine.standing(SESSION, &ben.key), Some(ChatStanding::Behind));

    // By bytes too: a chat that may hold 8 KiB holds no two messages of 5.
    let small = Machine::new(Bounds { chat_bytes: 8 << 10, ..ROOMY });
    let (mut ana, ben) = two(&small);
    ana.say(&small, SESSION, &"x".repeat(4000));
    ana.take_all(&small, SESSION);
    assert_eq!(small.standing(SESSION, &ben.key), Some(ChatStanding::Inside));
    ana.say(&small, SESSION, &"y".repeat(4000));
    assert_eq!(small.standing(SESSION, &ben.key), Some(ChatStanding::Behind));
}

#[test]
fn one_device_fills_only_its_share_of_a_chat_so_it_cant_put_the_others_behind_alone() {
    let machine = Machine::new(Bounds { poster_bytes: 6 << 10, ..ROOMY });
    let (mut ana, mut ben) = two(&machine);
    ana.say(&machine, SESSION, &"a".repeat(2 << 10));
    ana.say(&machine, SESSION, &"b".repeat(2 << 10));
    let sent = ana.chat.as_mut().unwrap().send(yori_chat::Text::new("c".repeat(2 << 10)).unwrap()).unwrap();
    let third = || ChatPost::ToChat(Bytes::from(sent.ciphertext.clone()));
    assert_eq!(ana.post(&machine, SESSION, third()), Err(ChatRefusal::HoldingTooMuch { most: 6 << 10 }));
    assert_eq!(machine.standing(SESSION, &ben.key), Some(ChatStanding::Inside));
    // Ben's own share is his; and once everyone took hers, she posts again.
    ben.say(&machine, SESSION, &"d".repeat(2 << 10));
    ana.take_all(&machine, SESSION);
    ben.take_all(&machine, SESSION);
    assert!(ana.post(&machine, SESSION, third()).is_ok());
}

#[test]
fn a_chat_comes_back_from_its_files_as_it_was_kept_and_what_a_dead_write_left_goes() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::opening(&machine, SESSION);
    let said = [ana.say(&machine, SESSION, "one"), ana.say(&machine, SESSION, "two")];
    machine.relays.taken(SESSION, &ana.key, &machine.chat_id(SESSION), said[0]).unwrap().unwrap();
    let before = machine.look(SESSION, &ana.key);
    // What a write that died before its state was written leaves behind:
    // an item no state counts, and a temp file of a process that is gone.
    let folder = machine.folder(SESSION);
    let orphan = folder.join(format!("{:016x}.item", said[1] + 1));
    std::fs::copy(folder.join(format!("{:016x}.item", said[1])), &orphan).unwrap();
    let temp = folder.join(".hot.2147483646.tmp");
    std::fs::write(&temp, b"half a state").unwrap();
    let key_temp = machine.scratch.path().join(".chat-relay.key.2147483646.tmp");
    std::fs::write(&key_temp, b"half a key").unwrap();

    let machine = machine.restarted(ROOMY);
    let after = machine.look(SESSION, &ana.key);
    assert_eq!(after.status, before.status);
    assert_eq!((orders(&after), after.items), ([said[1]].to_vec(), before.items));
    assert!(!orphan.exists() && !temp.exists() && !key_temp.exists());
    // And goes on: the next message is ordered after the last kept.
    assert_eq!(ana.say(&machine, SESSION, "three"), said[1] + 1);
}

#[test]
fn a_chat_left_alone_keeps_every_file_what_a_dead_write_left_too() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::opening(&machine, SESSION);
    let said = ana.say(&machine, SESSION, "one");
    let folder = machine.folder(SESSION);
    std::fs::copy(folder.join(format!("{said:016x}.item")), folder.join(format!("{:016x}.item", said + 1))).unwrap();
    std::fs::write(folder.join(".hot.2147483646.tmp"), b"half a state").unwrap();
    let files = machine.files(SESSION);

    // Without its relay keys the chat can't be had back.
    let machine = machine.restarted_without_its_device_key();
    assert_eq!(machine.files(SESSION), files, "left alone for its relay keys");
    // An item a later release wrote leaves it alone too.
    let item = folder.join(format!("{said:016x}.item"));
    let mut newer = std::fs::read(&item).unwrap();
    newer[8..12].copy_from_slice(&3u32.to_be_bytes());
    std::fs::write(&item, newer).unwrap();
    let machine = machine.restarted(ROOMY);
    assert_eq!(machine.files(SESSION), files, "left alone for a later release's item");
}

#[test]
fn an_item_that_cant_be_read_back_is_lost_to_whoever_was_owed_it() {
    let machine = Machine::new(ROOMY);
    let (mut ana, ben) = two(&machine);
    let said = ana.say(&machine, SESSION, "kept badly");
    ana.take_all(&machine, SESSION);
    std::fs::write(machine.folder(SESSION).join(format!("{said:016x}.item")), b"not an item").unwrap();
    let machine = machine.restarted(ROOMY);
    assert_eq!(machine.standing(SESSION, &ben.key), Some(ChatStanding::Behind));
    assert_eq!(machine.standing(SESSION, &ana.key), Some(ChatStanding::Inside), "she had taken it");
}

#[test]
fn a_chat_that_cant_be_written_is_as_it_was_kept_and_the_request_is_refused_not_kept() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::opening(&machine, SESSION);
    let first = ana.say(&machine, SESSION, "kept");
    let folder = machine.folder(SESSION);
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    let sent = ana.chat.as_mut().unwrap().send(yori_chat::Text::new("not kept").unwrap()).unwrap();
    let post = || ChatPost::ToChat(Bytes::from(sent.ciphertext.clone()));
    assert_eq!(machine.relays.post(SESSION, &ana.key, post()).unwrap(), Err(ChatRefusal::NotKept));
    assert_eq!(orders(&machine.look(SESSION, &ana.key)), [first], "memory is not ahead of the files");

    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(ana.post(&machine, SESSION, post()), Ok(first + 1));
}

/// The most of a chat's state that is read back, as the docs promise
/// (`docs/architecture.md`, `state/chat-relay/`).
const STATE_READ_BACK: usize = 16 << 20;

#[test]
fn a_cold_file_past_what_is_read_back_is_never_written_and_the_chat_goes_on_as_it_was_kept() {
    // No cap on the devices waiting, so their key
    // packages alone take the cold file past what is read back.
    let machine = Machine::new(Bounds { waiting: usize::MAX, ..ROOMY });
    let (mut ana, mut ben) = two(&machine);
    // Devices with a role wait to be let in, each with as many key
    // packages as it may give, each as big as it may be: the state grows
    // with them. Given in memory to just short of what is read back, and
    // written once.
    let packages = vec![Bytes::from(vec![7; MAX_KEY_PACKAGE]); MAX_KEY_PACKAGES];
    let with_a_role = |n: usize| -> ChatDevice {
        let device = [&[0xee; 24][..], &n.to_be_bytes()].concat().try_into().unwrap();
        machine.give_role(device, false);
        device
    };
    let (kept, each) = {
        let mut inner = machine.relays.inner.lock().unwrap();
        let chat = inner.chats.get_mut(&SESSION).unwrap();
        // The cold file's size once each of `devices` gave its key packages.
        let mut size_with = |devices: std::ops::Range<usize>| {
            devices.for_each(|n| chat.give_key_packages(with_a_role(n), packages.clone()).unwrap());
            store::encode_cold(&chat.cold_file(), chat.carried().cold.as_ref()).unwrap().bytes.len()
        };
        let one = size_with(0..1);
        let two = size_with(1..2);
        let each = two - one;
        (size_with(2..2 + (STATE_READ_BACK - two) / each), each)
    };
    assert!(kept <= STATE_READ_BACK && kept + each > STATE_READ_BACK, "{kept} and {each} more");
    machine.relays.tend();
    let cold = |machine: &Machine| {
        let names = machine.files(SESSION);
        let name = names.iter().find(|name| name.starts_with("cold-")).expect("a cold file").clone();
        usize::try_from(std::fs::metadata(machine.folder(SESSION).join(name)).unwrap().len()).unwrap()
    };
    assert_eq!(cold(&machine), kept);
    let waited = machine.look(SESSION, &ana.key).status.open().cloned().unwrap().waiting;

    // One device more would take it past: it isn't kept, and the chat is
    // as it was kept, which the log says why.
    let one_more = with_a_role(waited.len());
    let refused = machine.relays.give_key_packages(SESSION, one_more, packages).unwrap();
    assert_eq!(refused, Err(ChatRefusal::NotKept));
    let logged = machine.logged.lock().unwrap().join("\n");
    assert!(logged.contains(&format!("more than the {STATE_READ_BACK} read back")), "{logged}");
    assert_eq!(cold(&machine), kept, "nothing more is written");
    assert_eq!(machine.standing(SESSION, &one_more), Some(ChatStanding::Outside { key_packages: 0 }));

    // What is on disk reads back, and the chat goes on.
    let machine = machine.restarted(ROOMY);
    assert_eq!(machine.look(SESSION, &ana.key).status.open().cloned().unwrap().waiting, waited);
    ana.say(&machine, SESSION, "still here");
    let took = ben.take_all(&machine, SESSION);
    assert!(matches!(&took[..], [Received::Message(said)] if said.text().as_str() == "still here"), "{took:?}");
    assert!(cold(&machine) <= STATE_READ_BACK);
}

#[test]
fn a_message_posted_again_is_answered_with_the_place_it_was_given_and_held_once_after_a_restart_too() {
    let machine = Machine::new(ROOMY);
    let (mut ana, mut ben) = two(&machine);
    let sent = ana.chat.as_mut().unwrap().send(yori_chat::Text::new("did it go?").unwrap()).unwrap();
    let post = || ChatPost::ToChat(Bytes::from(sent.ciphertext.clone()));
    let first = ana.post(&machine, SESSION, post()).unwrap();
    // Her client didn't hear back, and posts it again; so does Ben, as a
    // replay: each is told where it was put, and it is held once.
    assert_eq!(ana.post(&machine, SESSION, post()), Ok(first));
    assert_eq!(ben.post(&machine, SESSION, post()), Ok(first));
    assert_eq!(orders(&machine.look(SESSION, &ben.key)), [first]);
    let machine = machine.restarted(ROOMY);
    assert_eq!(ana.post(&machine, SESSION, post()), Ok(first));
    let took = ben.take_all(&machine, SESSION);
    assert!(matches!(&took[..], [Received::Message(said)] if said.text().as_str() == "did it go?"), "{took:?}");
    assert_eq!(ana.say(&machine, SESSION, "next"), first + 1);
}

#[test]
fn a_message_posted_again_by_a_device_out_of_the_chat_since_is_answered_with_the_place_it_was_given() {
    let machine = Machine::new(ROOMY);
    let (mut ana, mut ben) = two(&machine);
    let sent = ben.chat.as_mut().unwrap().send(yori_chat::Text::new("taken, then ben was out").unwrap()).unwrap();
    let post = || ChatPost::ToChat(Bytes::from(sent.ciphertext.clone()));
    let first = ben.post(&machine, SESSION, post()).unwrap();
    // Ana's, an owner's device, takes Ben out of the chat (he keeps his
    // role) before his client hears back: it posts the message again.
    let removal = ana.chat.as_mut().unwrap().remove(&yori_net::PublicKey::from_bytes(ben.key).unwrap()).unwrap();
    assert!(ana.post(&machine, SESSION, ChatPost::ToChat(removal.commit.into())).is_ok());
    assert_eq!(ben.post(&machine, SESSION, post()), Ok(first), "taken, which only the relay knows");
    // Anything new of his is refused.
    let new = ben.chat.as_mut().unwrap().send(yori_chat::Text::new("after").unwrap()).unwrap();
    let refused = ben.post(&machine, SESSION, ChatPost::ToChat(new.ciphertext.into()));
    assert_eq!(refused, Err(ChatRefusal::NotInChat { device: ben.key }));
}

#[test]
fn a_write_that_fails_reads_nothing_back_and_moves_nothing_aside() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::opening(&machine, SESSION);
    let first = ana.say(&machine, SESSION, "kept");
    let folder = machine.folder(SESSION);
    // What the disk would give back now is damaged: never read for a
    // write that failed.
    std::fs::write(folder.join("hot"), b"damaged on disk").unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    let sent = ana.chat.as_mut().unwrap().send(yori_chat::Text::new("not kept").unwrap()).unwrap();
    let refused = machine.relays.post(SESSION, &ana.key, ChatPost::ToChat(Bytes::from(sent.ciphertext))).unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(refused, Err(ChatRefusal::NotKept));
    let logged = machine.logged.lock().unwrap().join("\n");
    assert!(!logged.contains("moved aside") && folder.exists(), "{logged}");
    assert_eq!(orders(&machine.look(SESSION, &ana.key)), [first], "the chat goes on as it was");
}

#[test]
fn a_request_that_changes_nothing_writes_nothing() {
    let machine = Machine::new(ROOMY);
    let ana = Device::opening(&machine, SESSION);
    let state = machine.folder(SESSION).join("hot");
    // Were it written again, it would be a new file: written whole, renamed in.
    let inode = |path: &std::path::Path| std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(path).unwrap());
    let before = inode(&state);
    let mut watching = machine.relays.changes(SESSION);
    watching.borrow_and_update();
    let noise = ChatPost::ToChat(Bytes::from_static(b"not the chat's"));
    assert!(matches!(ana.post(&machine, SESSION, noise), Err(ChatRefusal::Invalid { .. })));
    machine.relays.taken(SESSION, &ana.key, &machine.chat_id(SESSION), 0).unwrap().unwrap();
    machine.relays.tend();
    assert_eq!(inode(&state), before);
    assert!(!watching.has_changed().unwrap(), "and wakes no watch");
}

#[test]
fn a_chat_that_cant_be_read_is_moved_aside_and_a_newer_formats_is_left_alone() {
    let machine = Machine::new(ROOMY);
    let ana = Device::opening(&machine, 1);
    let ben = Device::opening(&machine, 2);
    let cy = Device::opening(&machine, 3);
    let (bad, newer_file) = (machine.folder(1).join("hot"), machine.folder(2).join("hot"));
    std::fs::write(&bad, b"not a chat's state").unwrap();
    let mut newer = std::fs::read(&newer_file).unwrap();
    newer[8..12].copy_from_slice(&3u32.to_be_bytes());
    std::fs::write(&newer_file, &newer).unwrap();
    // A format no build wrote: not this one's to guess at.
    let unknown_file = machine.folder(3).join("hot");
    let mut unknown = std::fs::read(&unknown_file).unwrap();
    unknown[8..12].copy_from_slice(&0u32.to_be_bytes());
    std::fs::write(&unknown_file, &unknown).unwrap();

    let machine = machine.restarted(ROOMY);
    assert_eq!(machine.standing(1, &ana.key), None);
    assert!(!bad.exists(), "moved aside");
    assert_eq!(machine.standing(3, &cy.key), None);
    assert!(!unknown_file.exists(), "moved aside");
    let aside = std::fs::read_dir(machine.folder(1).parent().unwrap()).unwrap();
    assert!(aside.flatten().any(|entry| entry.file_name().to_string_lossy().contains(".corrupt-")));
    // A chat can be opened anew where one was moved aside; never over a later release's.
    Device::opening(&machine, 1);
    let again = ben.chat.as_ref().unwrap().public_state().unwrap();
    let refused = machine.relays.open(2, ben.key, &again).unwrap();
    assert_eq!(refused, Err(ChatRefusal::Waits { why: yori_proto::WhyWaits::NewerBuild }));
    assert_eq!(std::fs::read(&newer_file).unwrap(), newer);
}

#[test]
fn a_watch_of_a_session_that_ended_as_it_was_asked_for_is_never_begun_and_leaves_nothing() {
    let machine = Machine::new(ROOMY);
    Device::opening(&machine, 1);
    machine.relays.session_ended(1);
    // Its watch subscribed only after the session's end was told: told
    // nothing, it would wait for ever.
    assert!(machine.relays.changes_if(1, || false).is_none());
    assert!(machine.relays.wakes.lock().unwrap().is_empty(), "nothing left that no watch waits on");
    // One subscribed while the session lives hears it end.
    let changes = machine.relays.changes_if(2, || true).unwrap();
    machine.relays.session_ended(2);
    assert!(changes.has_changed().is_err());
}

#[test]
fn a_sessions_chat_goes_with_it_and_so_do_those_of_sessions_that_ended_with_no_daemon() {
    let machine = Machine::new(ROOMY);
    let (mut ana, mut ben) = (Device::opening(&machine, 1), Device::opening(&machine, 2));
    ana.say(&machine, 1, "one");
    ben.say(&machine, 2, "two");
    machine.relays.session_ended(1);
    assert!(!machine.folder(1).exists() && machine.folder(2).exists());
    assert_eq!(ana.post(&machine, 1, ChatPost::ToChat(Bytes::new())), Err(ChatRefusal::NoChat));

    let machine = machine.restarted(ROOMY);
    machine.relays.settle(&[3].into());
    assert!(!machine.folder(2).exists());
    assert_eq!(machine.standing(2, &ben.key), None);
}

#[test]
fn once_a_handover_took_the_files_nothing_is_changed_until_it_fails() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::opening(&machine, SESSION);
    machine.relays.seal();
    let sent = ana.chat.as_mut().unwrap().send(yori_chat::Text::new("too late").unwrap()).unwrap();
    let post = || ChatPost::ToChat(Bytes::from(sent.ciphertext.clone()));
    assert_eq!(machine.relays.post(SESSION, &ana.key, post()).unwrap(), Err(ChatRefusal::Restarting));
    assert_eq!(machine.files(SESSION), ["cold-0000000000000001", "hot"]);
    machine.relays.unseal();
    assert!(ana.post(&machine, SESSION, post()).is_ok());
}
