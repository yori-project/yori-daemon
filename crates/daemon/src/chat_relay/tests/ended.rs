//! A chat's end and a chat's id: a
//! chat's id begins with the session's `next`, 16 random bytes the
//! machine keeps in memory and chooses anew after every end, so no chat
//! that ended is opened again; an end is recorded first by one rename,
//! and a disk that can't record it leaves the chat live; an owner drops
//! a chat that is stuck, never a healthy one.

use super::fake_disk::{Failing, FakeDisk, Op};
use super::room::{Device, Machine, ROOMY, SESSION};
use super::writes::Dying;
use crate::chat_relay::disk::{Disk as _, OnDisk};
use crate::worktrees::scratch::Scratch;
use std::sync::Arc;
use yori_proto::{CannotFollow, ChatNow, ChatRefusal, ChatStanding, WhyWaits};

/// `device`, the only owner's in the session's chat, can't follow it: the
/// chat ends, unless its end can't be recorded.
fn end(machine: &Machine, device: &mut Device) {
    device.say(machine, SESSION, "the last of it");
    machine.report(&device.key, machine.epoch(SESSION), CannotFollow::NoState).unwrap();
}

/// What stands in the folder of relayed chats, by name.
fn relayed(machine: &Machine) -> Vec<String> {
    let folder = machine.folder(SESSION).parent().unwrap().to_path_buf();
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut names: Vec<String> = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// The id of the session's chat on `machine`, if it has one.
fn chat_of(machine: &Machine) -> Option<bytes::Bytes> {
    machine.look(SESSION, &[0; 32]).status.open().map(|open| open.id.clone())
}

#[test]
fn a_chat_that_ended_is_never_opened_again_its_session_given_a_new_next() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::new(&machine, true);
    let next = machine.next(SESSION);
    assert_eq!(machine.next(SESSION), next, "kept while the session has no chat");
    let first = ana.home_create(&machine);
    assert_eq!(machine.relays.open(SESSION, ana.key, &first).unwrap(), Ok(()));
    assert!(chat_of(&machine).is_some_and(|id| id.starts_with(&next)), "opened under its next");
    end(&machine, &mut ana);
    assert_eq!(chat_of(&machine), None, "ended");
    assert_ne!(machine.next(SESSION), next, "a new next after an end");
    // Its client still holds it, and opens it again: never under the new.
    assert_eq!(machine.relays.open(SESSION, ana.key, &first).unwrap(), Err(ChatRefusal::NotNext));
    assert!(relayed(&machine).iter().all(|name| !name.contains(".ended-")), "the ended folder is removed");
}

#[test]
fn an_id_not_beginning_with_next_is_refused_and_changes_nothing() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::new(&machine, true);
    let next = machine.next(SESSION);
    let made = ana.home_create_as(&machine, yori_chat::ChatId::from_bytes(vec![9; 32]));
    assert_eq!(machine.relays.open(SESSION, ana.key, &made).unwrap(), Err(ChatRefusal::NotNext));
    let short = ana.home_create_as(&machine, yori_chat::ChatId::from_bytes(next.to_vec()));
    assert_eq!(machine.relays.open(SESSION, ana.key, &short).unwrap(), Err(ChatRefusal::NotNext));
    assert_eq!((chat_of(&machine), machine.next(SESSION)), (None, next), "changed");
}

#[test]
fn the_same_open_asked_again_after_it_was_not_kept_is_done() {
    let scratch = Scratch::new();
    let disk = Arc::new(FakeDisk::new(&scratch.path().join("state")));
    let machine = Machine::in_home(scratch, disk.clone(), ROOMY);
    let mut ana = Device::new(&machine, true);
    let made = ana.home_create(&machine);
    disk.fail(Failing::When(Box::new(|op| matches!(op, Op::Write(..)))));
    assert_eq!(machine.relays.open(SESSION, ana.key, &made).unwrap(), Err(ChatRefusal::NotKept));
    disk.fail(Failing::None);
    assert_eq!(machine.relays.open(SESSION, ana.key, &made).unwrap(), Ok(()), "its next moved on");
}

#[test]
fn two_owners_opening_at_once_make_two_ids_and_only_the_first_is_opened() {
    let machine = Machine::new(ROOMY);
    let (mut ana, mut bo) = (Device::new(&machine, true), Device::new(&machine, true));
    let (anas, bos) = (ana.home_create(&machine), bo.home_create(&machine));
    assert_ne!(ana.chat.as_ref().unwrap().id(), bo.chat.as_ref().unwrap().id(), "the same id");
    assert_eq!(machine.relays.open(SESSION, ana.key, &anas).unwrap(), Ok(()));
    assert_eq!(machine.relays.open(SESSION, bo.key, &bos).unwrap(), Err(ChatRefusal::AlreadyOpen));
    assert_eq!(chat_of(&machine).as_deref(), Some(ana.chat.as_ref().unwrap().id().as_bytes()));
}

#[test]
fn an_open_whose_answer_was_lost_asked_again_keeps_its_chat() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::new(&machine, true);
    let made = ana.home_create(&machine);
    assert_eq!(machine.relays.open(SESSION, ana.key, &made).unwrap(), Ok(()));
    // Its `Done` lost, it asks again: refused, and nothing is changed.
    assert_eq!(machine.relays.open(SESSION, ana.key, &made).unwrap(), Err(ChatRefusal::AlreadyOpen));
    assert_eq!(chat_of(&machine).as_deref(), Some(ana.chat.as_ref().unwrap().id().as_bytes()));
    assert_eq!(machine.standing(SESSION, &ana.key), Some(ChatStanding::Inside));
}

#[test]
fn every_state_a_power_loss_leaves_of_an_end_and_the_open_after_never_has_the_ended_chat_back() {
    let scratch = Scratch::new();
    let disk = Arc::new(FakeDisk::new(&scratch.path().join("state")));
    let machine = Machine::in_home(scratch, disk.clone(), ROOMY);
    let mut ana = Device::opening(&machine, SESSION);
    let old = chat_of(&machine);
    disk.settle();
    end(&machine, &mut ana);
    // Told once the chat is gone from memory: its end's sync is the last.
    let told_at = disk.done().iter().rposition(|op| matches!(op, Op::SyncDir(_))).unwrap() + 1;
    let mut next = ana.afresh(&machine);
    let made = next.home_create(&machine);
    assert_eq!(machine.relays.open(SESSION, next.key, &made).unwrap(), Ok(()));
    let new = chat_of(&machine);
    let mut machine = machine;
    for loss in disk.power_losses() {
        let upto = loss.upto;
        machine = machine.restarted_on(Arc::new(loss.disk), ROOMY);
        let back = chat_of(&machine);
        assert!(back.is_none() || back == new || (back == old && upto < told_at), "back after its end: at {upto}");
    }
}

#[test]
fn a_relay_killed_at_any_operation_of_an_end_or_the_open_after_never_has_the_ended_chat_back() {
    let operations = {
        let dying = Arc::new(Dying::default());
        let machine = Machine::on(dying.clone(), ROOMY);
        let mut ana = Device::opening(&machine, SESSION);
        ana.say(&machine, SESSION, "the last of it");
        dying.die_after(usize::MAX);
        end_and_open(&machine, &mut ana);
        dying.done()
    };
    for at in 0..operations {
        let dying = Arc::new(Dying::default());
        let machine = Machine::on(dying.clone(), ROOMY);
        let mut ana = Device::opening(&machine, SESSION);
        let old = chat_of(&machine);
        ana.say(&machine, SESSION, "the last of it");
        dying.die_after(at);
        let told_ended = end_and_open(&machine, &mut ana);
        let machine = machine.restarted_on(Arc::new(OnDisk), ROOMY);
        let back = chat_of(&machine);
        assert!(!(told_ended && back == old), "killed at {at}: told it ended, and had back");
    }
}

/// The chat ends as Ana reports she can't follow it, and a new one is
/// opened: whether its end was told.
fn end_and_open(machine: &Machine, ana: &mut Device) -> bool {
    let chat = machine.chat_id(SESSION);
    let epoch = machine.look(SESSION, &[0; 32]).status.open().map_or(0, |open| open.epoch);
    let reported = machine.relays.cannot_follow(SESSION, &ana.key, &chat, (epoch, CannotFollow::NoState)).unwrap();
    let told_ended = reported.is_ok() && chat_of(machine).is_none();
    if told_ended {
        let mut next = ana.afresh(machine);
        let made = next.home_create(machine);
        let _ = machine.relays.open(SESSION, next.key, &made).unwrap();
    }
    told_ended
}

#[test]
fn an_end_the_disk_cant_record_leaves_the_chat_live_said_once_and_the_next_tend_ends_it() {
    let scratch = Scratch::new();
    let disk = Arc::new(FakeDisk::new(&scratch.path().join("state")));
    let machine = Machine::in_home(scratch, disk.clone(), ROOMY);
    let mut ana = Device::opening(&machine, SESSION);
    let old = chat_of(&machine);
    let place = machine.folder(SESSION);
    disk.fail(Failing::When(Box::new(move |op| matches!(op, Op::Rename(from, _) if *from == place))));
    end(&machine, &mut ana);
    assert_eq!(chat_of(&machine), old, "ended while its end couldn't be recorded");
    machine.relays.tend();
    let logged = machine.logged.lock().unwrap().join("\n");
    assert_eq!(logged.matches("its end couldn't be recorded").count(), 1, "said again: {logged}");
    disk.fail(Failing::None);
    machine.relays.tend();
    assert_eq!(chat_of(&machine), None, "never ended once the disk recorded");
}

#[test]
fn files_in_a_chats_place_no_chat_stands_for_are_moved_aside_before_an_open_not_kept_if_they_cant_be() {
    let scratch = Scratch::new();
    let disk = Arc::new(FakeDisk::new(&scratch.path().join("state")));
    let machine = Machine::in_home(scratch, disk.clone(), ROOMY);
    let mut ana = Device::new(&machine, true);
    let made = ana.home_create(&machine);
    let place = machine.folder(SESSION);
    disk.make_dir(place.parent().unwrap()).unwrap();
    disk.make_dir(&place).unwrap();
    disk.put(&place.join("hot"), b"a chat's files, read by no chat here");
    let place = machine.folder(SESSION);
    disk.fail(Failing::When(Box::new(move |op| matches!(op, Op::Rename(from, _) if *from == place))));
    assert_eq!(machine.relays.open(SESSION, ana.key, &made).unwrap(), Err(ChatRefusal::NotKept));
    disk.fail(Failing::None);
    assert_eq!(machine.relays.open(SESSION, ana.key, &made).unwrap(), Ok(()));
    let relayed = disk.names(machine.folder(SESSION).parent().unwrap());
    assert!(relayed.iter().any(|name| name.contains(".corrupt-")), "not moved aside: {relayed:?}");
}

/// A machine on the fake disk whose chat can't be read now: it waits.
fn stuck() -> (Machine, Arc<FakeDisk>, Device, std::path::PathBuf) {
    let scratch = Scratch::new();
    let disk = Arc::new(FakeDisk::new(&scratch.path().join("state")));
    let machine = Machine::in_home(scratch, disk.clone(), ROOMY);
    let ana = Device::opening(&machine, SESSION);
    disk.settle();
    let hot = machine.folder(SESSION).join("hot");
    disk.unreadable(&hot, true);
    (machine.restarted(ROOMY), disk, ana, hot)
}

#[test]
fn a_stuck_chat_is_dropped_by_an_owners_device_kept_aside_and_the_session_opens_afresh() {
    let (machine, disk, ana, _) = stuck();
    let ben = Device::new(&machine, false);
    assert!(matches!(machine.look(SESSION, &ana.key).status.chat, ChatNow::Waits { why: WhyWaits::Unreadable, .. }));
    assert_eq!(machine.relays.drop_stuck(SESSION, &ben.key).unwrap(), Err(ChatRefusal::OwnersOnly));
    assert_eq!(machine.relays.drop_stuck(SESSION, &ana.key).unwrap(), Ok(()));
    assert!(matches!(machine.look(SESSION, &ana.key).status.chat, ChatNow::None { .. }), "opened afresh");
    let relayed = disk.names(machine.folder(SESSION).parent().unwrap());
    assert!(relayed.iter().any(|name| name.contains(".dropped-")), "not kept aside: {relayed:?}");
    let logged = machine.logged.lock().unwrap().join("\n");
    assert!(logged.contains("dropped the chat") && logged.contains("couldn't be read"), "{logged}");
    // Kept as it was, never read again: a restart has no chat.
    let machine = machine.restarted(ROOMY);
    assert!(matches!(machine.look(SESSION, &ana.key).status.chat, ChatNow::None { .. }));
}

#[test]
fn a_healthy_chat_or_one_had_back_on_the_drops_own_read_is_not_stuck() {
    let (machine, disk, ana, hot) = stuck();
    disk.unreadable(&hot, false);
    assert_eq!(machine.relays.drop_stuck(SESSION, &ana.key).unwrap(), Err(ChatRefusal::NotStuck));
    assert_eq!(machine.standing(SESSION, &ana.key), Some(ChatStanding::Inside), "had back, and kept");
    assert_eq!(machine.relays.drop_stuck(SESSION, &ana.key).unwrap(), Err(ChatRefusal::NotStuck));
    assert_eq!(machine.relays.drop_stuck(SESSION + 1, &ana.key).unwrap(), Err(ChatRefusal::NotStuck), "no chat");
}

#[test]
fn how_long_a_chat_has_waited_grows_with_the_clock_and_starts_again_for_another_reason() {
    let (machine, _, ana, _) = stuck();
    let waited = |machine: &Machine| match machine.look(SESSION, &ana.key).status.chat {
        ChatNow::Waits { why, waited } => (why, waited),
        other => panic!("not waiting: {other:?}"),
    };
    assert_eq!(waited(&machine), (WhyWaits::Unreadable, 0));
    machine.clock.advance(90_000);
    assert_eq!(waited(&machine), (WhyWaits::Unreadable, 90_000));
    let known = machine.roles.lock().unwrap().take();
    assert_eq!(waited(&machine), (WhyWaits::Roles, 0), "another reason counts again");
    *machine.roles.lock().unwrap() = known;
}

#[test]
fn a_look_writes_nothing_and_answers_while_the_disk_cant_be_written_or_once_sealed() {
    use std::os::unix::fs::PermissionsExt as _;
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: permissions don't stop root from writing the folder of relayed chats");
        return;
    }
    let machine = Machine::new(ROOMY);
    let relayed_dir = machine.folder(SESSION).parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&relayed_dir).unwrap();
    std::fs::set_permissions(&relayed_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let answered = machine.relays.look(SESSION, &[0; 32], 0).map(|look| look.expect("its session lives").status);
    std::fs::set_permissions(&relayed_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(answered.unwrap().chat, ChatNow::None { .. }), "answered");
    machine.relays.seal();
    machine.relays.look(SESSION + 1, &[0; 32], 0).unwrap();
    assert_eq!(relayed(&machine), Vec::<String>::new(), "nothing written by a look");
}

#[test]
fn a_chat_left_under_an_ended_name_goes_as_a_daemon_starts() {
    let machine = Machine::new(ROOMY);
    let ana = Device::opening(&machine, SESSION);
    let left = machine.folder(SESSION).with_file_name(format!("{SESSION:016x}.ended-x"));
    std::fs::create_dir(&left).unwrap();
    std::fs::write(left.join("hot"), b"what an end left").unwrap();
    let machine = machine.restarted(ROOMY);
    assert!(!left.exists(), "removed");
    assert_eq!(machine.standing(SESSION, &ana.key), Some(ChatStanding::Inside), "the live one kept");
}

#[test]
fn a_session_that_ends_takes_what_was_dropped_or_moved_aside_with_it() {
    let (machine, _, ana, _) = stuck();
    assert_eq!(machine.relays.drop_stuck(SESSION, &ana.key).unwrap(), Ok(()));
    machine.relays.session_ended(SESSION);
    assert_eq!(relayed(&machine), Vec::<String>::new());
}

#[test]
fn a_daemon_that_handed_over_writes_nothing_as_its_key_changes_and_carrying_on_takes_it() {
    let machine = Machine::new(ROOMY);
    let ana = Device::opening(&machine, SESSION);
    machine.relays.rebound(machine.device_key());
    assert!(machine.folder(SESSION).exists(), "the key it has: nothing changes");
    let before = relayed(&machine);
    let new = yori_net::DeviceKey::generate().unwrap();
    machine.relays.seal();
    machine.relays.rebound(&new);
    assert_eq!(relayed(&machine), before, "sealed: nothing written");
    // The handover failed: it carries on, and is asked again.
    machine.relays.unseal();
    machine.relays.rebound(&new);
    assert!(!machine.folder(SESSION).exists(), "the chat that named the old key went");
    assert_eq!(machine.standing(SESSION, &ana.key), None);
}

#[test]
fn an_open_or_a_look_that_comes_after_its_session_ended_keeps_nothing_of_it() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::new(&machine, true);
    // Made while the session lived, asked for as it ends.
    let public_state = ana.home_create(&machine);
    machine.session_ends(SESSION);
    assert_eq!(machine.relays.open(SESSION, ana.key, &public_state).unwrap(), Err(ChatRefusal::NoSession));
    assert!(machine.relays.look(SESSION, &ana.key, 0).unwrap().is_none(), "looked at as if it lived");
    assert!(relayed(&machine).is_empty(), "a chat kept for a session that ended: {:?}", relayed(&machine));
    assert!(!machine.relays.inner.lock().unwrap().next.contains_key(&SESSION), "a next kept for it");
}
