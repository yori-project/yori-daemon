//! What the relay does by who has a role: a device without one is asked out, a
//! chat nobody can follow is deleted, and while roles can't be read nothing is
//! decided.

use super::room::{DAY, Device, Machine, ROOMY, SESSION};
use bytes::Bytes;
use yori_chat::{ProposedChange, Proposer, Received};
use yori_net::DeviceKey;
use yori_proto::{ChatNow, ChatPost, ChatRefusal, ChatStanding, WhyWaits};

/// How many times `took` holds the relay's request to remove `device`.
fn asked_out(took: &[Received], device: &Device) -> usize {
    let asks = |received: &&Received| {
        matches!(received, Received::Proposal(p) if p.by == Proposer::Relay
            && matches!(&p.change, ProposedChange::Remove(removed) if *removed.device().as_bytes() == device.key))
    };
    took.iter().filter(asks).count()
}

fn three(machine: &Machine) -> (Device, Device, Device) {
    let mut ana = Device::opening(machine, SESSION);
    let (mut ben, mut cy) = (Device::new(machine, false), Device::new(machine, false));
    ana.let_in(machine, SESSION, &mut ben);
    ana.let_in(machine, SESSION, &mut cy);
    ben.take_all(machine, SESSION);
    (ana, ben, cy)
}

#[test]
fn while_the_roles_cant_be_read_nothing_is_changed_and_nobody_is_asked_out() {
    let machine = Machine::new(ROOMY);
    let (mut ana, mut ben, cy) = three(&machine);
    let chat = machine.chat_id(SESSION);
    let known = machine.roles.lock().unwrap().take();
    let files = machine.files(SESSION);

    // Who has a role changing, and the hourly look: nobody is asked out.
    machine.relays.tend();
    assert_eq!(machine.files(SESSION), files);
    // A commit, which would ask out every device without a role once it
    // is ordered: refused as the chat waiting, as every change is.
    let removal = ana.chat.as_mut().unwrap().remove(&yori_net::PublicKey::from_bytes(cy.key).unwrap()).unwrap();
    let post = || ChatPost::ToChat(Bytes::from(removal.commit.clone()));
    let waits = ChatRefusal::Waits { why: WhyWaits::Roles };
    assert_eq!(machine.relays.post(SESSION, &ana.key, post()).unwrap(), Err(waits.clone()));
    assert_eq!(machine.relays.taken(SESSION, &ana.key, &chat, 1).unwrap(), Err(waits));
    let status = machine.look(SESSION, &ana.key).status;
    assert_eq!(status.chat, ChatNow::Waits { why: WhyWaits::Roles, waited: 0 }, "told as a status");
    assert_eq!(machine.files(SESSION), files);

    // Read again, the chat is as it was, everyone in it.
    *machine.roles.lock().unwrap() = known;
    machine.relays.tend();
    assert_eq!(asked_out(&ben.take_all(&machine, SESSION), &cy), 0);
    assert_eq!(machine.look(SESSION, &ben.key).status.open().cloned().unwrap().devices.len(), 3);
}

#[test]
fn a_role_lost_while_no_daemon_ran_is_asked_out_when_one_starts() {
    let machine = Machine::new(ROOMY);
    let (mut ana, _ben, cy) = three(&machine);
    machine.relays.seal();
    machine.take_role(&cy.key);
    let machine = machine.restarted(ROOMY);
    assert_eq!(asked_out(&ana.take_all(&machine, SESSION), &cy), 1);
    // Asked once an epoch, however often the chats are looked at.
    machine.relays.tend();
    assert_eq!(asked_out(&ana.take_all(&machine, SESSION), &cy), 0);
}

#[test]
fn what_changed_while_a_handover_held_the_files_is_done_once_it_failed() {
    let machine = Machine::new(ROOMY);
    let (mut ana, _ben, cy) = three(&machine);
    let other = Device::opening(&machine, SESSION + 1);
    let files = machine.files(SESSION);
    machine.relays.seal();
    machine.take_role(&cy.key);
    machine.relays.tend();
    machine.relays.session_ended(SESSION + 1);
    assert_eq!(machine.files(SESSION), files, "sealed: nothing is changed");
    assert!(machine.folder(SESSION + 1).exists());

    // The daemon carries on: it says again who has a role and which
    // sessions live.
    machine.relays.unseal();
    machine.relays.settle(&[SESSION].into());
    machine.relays.tend();
    assert_eq!(asked_out(&ana.take_all(&machine, SESSION), &cy), 1);
    assert_eq!(machine.standing(SESSION + 1, &other.key), None);
    assert!(!machine.folder(SESSION + 1).exists());
}

#[test]
fn a_device_given_its_role_back_before_it_was_removed_is_behind_and_asked_out_all_the_same() {
    let machine = Machine::new(ROOMY);
    let (mut ana, _ben, cy) = three(&machine);
    machine.take_role(&cy.key);
    machine.relays.tend();
    machine.give_role(cy.key, false);
    machine.relays.tend();
    // He missed what was passed meanwhile: he starts afresh.
    assert_eq!(machine.standing(SESSION, &cy.key), Some(ChatStanding::Behind));
    assert_eq!(asked_out(&ana.take_all(&machine, SESSION), &cy), 1);
    assert!(ana.commit(&machine, SESSION).is_ok());
    assert_eq!(machine.standing(SESSION, &cy.key), Some(ChatStanding::Outside { key_packages: 0 }));
}

#[test]
fn a_chat_no_device_can_follow_any_more_is_deleted_and_the_next_to_open_chat_starts_afresh() {
    // Its only device lost its role: nobody is there to commit the removal.
    let machine = Machine::new(ROOMY);
    let ana = Device::opening(&machine, SESSION);
    let ben = Device::new(&machine, false);
    assert_eq!(machine.standing(SESSION, &ben.key), Some(ChatStanding::Outside { key_packages: 0 }));
    machine.take_role(&ana.key);
    machine.relays.tend();
    assert_eq!(machine.standing(SESSION, &ben.key), None);
    assert!(!machine.folder(SESSION).exists());
    Device::opening(&machine, SESSION);

    // Its only device fell behind: the same.
    let machine = Machine::new(ROOMY);
    let mut cy = Device::opening(&machine, SESSION);
    cy.say(&machine, SESSION, "never taken");
    machine.clock.advance(30 * DAY);
    machine.relays.tend();
    assert_eq!(machine.standing(SESSION, &cy.key), None);
    Device::opening(&machine, SESSION);
}

#[test]
fn only_the_relays_own_removals_and_an_owners_are_taken() {
    let machine = Machine::new(ROOMY);
    let mut owner = Device::new(&machine, true);
    let (mut ana, mut ben, cy) = three(&machine);
    ana.let_in(&machine, SESSION, &mut owner);
    ben.take_all(&machine, SESSION);
    let key_of = |device: &Device| yori_net::PublicKey::from_bytes(device.key).unwrap();

    // A member's commit removing a device that still has a role (the
    // owner's, here): refused, and the chat is as it was.
    let epoch = machine.look(SESSION, &ben.key).status.open().cloned().unwrap().epoch;
    let removal = ben.chat.as_mut().unwrap().remove(&key_of(&owner)).unwrap();
    let refused = ben.post(&machine, SESSION, ChatPost::ToChat(removal.commit.into()));
    assert_eq!(refused, Err(ChatRefusal::NotYoursToRemove { device: owner.key }));
    ben.chat.as_mut().unwrap().withdraw().unwrap();
    assert_eq!(machine.look(SESSION, &ben.key).status.open().cloned().unwrap().epoch, epoch);

    // The owner's device removes Cy from the chat alone: taken. Cy keeps
    // his role, is held nothing more, and nothing is asked about him.
    let removal = owner.chat.as_mut().unwrap().remove(&key_of(&cy)).unwrap();
    assert!(owner.post(&machine, SESSION, ChatPost::ToChat(removal.commit.into())).is_ok());
    assert_eq!(asked_out(&ben.take_all(&machine, SESSION), &cy), 0);
    assert_eq!(machine.standing(SESSION, &cy.key), Some(ChatStanding::Outside { key_packages: 0 }));
    machine.relays.tend();
    assert_eq!(asked_out(&ben.take_all(&machine, SESSION), &cy), 0);

    // A removal the relay asked for: any device commits it.
    machine.take_role(&ana.key);
    machine.relays.tend();
    assert_eq!(asked_out(&ben.take_all(&machine, SESSION), &ana), 1);
    assert!(ben.commit(&machine, SESSION).is_ok());
    assert!(!machine.look(SESSION, &ben.key).status.open().cloned().unwrap().devices.contains(&ana.key));
}

#[test]
fn each_device_in_the_chat_takes_one_key_package_of_a_waiting_device() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::opening(&machine, SESSION);
    let mut ben = Device::new(&machine, true);
    ana.let_in(&machine, SESSION, &mut ben);
    let mut cy = Device::new(&machine, false);
    ana.let_in(&machine, SESSION, &mut cy);
    let dee = Device::new(&machine, false);
    let packages = || (0..3).map(|n| Bytes::from(vec![n; 8])).collect::<Vec<Bytes>>();
    machine.relays.give_key_packages(SESSION, dee.key, packages()).unwrap().unwrap();
    let take = |asker: &Device| machine.relays.take_key_package(SESSION, &asker.key, &dee.key).unwrap();
    // Only an owner's device adds, so only one takes a key package.
    assert_eq!(take(&cy), Err(ChatRefusal::OwnersOnly));
    let hers = take(&ana).unwrap();
    // Asked again (her answer was lost on its way): the same one, never
    // another.
    assert_eq!(take(&ana), Ok(hers.clone()), "the one she took");
    assert!(take(&ben).is_ok_and(|his| his != hers));
    assert_eq!(machine.standing(SESSION, &dee.key), Some(ChatStanding::Outside { key_packages: 1 }));
    // Dee gives key packages again: each may take one of those.
    machine.relays.give_key_packages(SESSION, dee.key, packages()).unwrap().unwrap();
    assert!(take(&ana).is_ok());
    assert_eq!(machine.standing(SESSION, &dee.key), Some(ChatStanding::Outside { key_packages: 2 }));
}

#[test]
fn a_new_device_key_is_a_new_relay_identity_and_the_chats_that_named_the_old_one_go() {
    let machine = Machine::new(ROOMY);
    let ana = Device::opening(&machine, SESSION);
    let before = machine.look(SESSION, &ana.key).status.relay().expect("a relay").clone();
    let new_key = DeviceKey::generate().unwrap();
    machine.relays.rebound(&new_key);
    let after = machine.look(SESSION, &ana.key).status;
    assert_eq!(after.open(), None);
    let after = after.relay().expect("a relay");
    assert_eq!(after[..32], *new_key.public().as_bytes());
    assert_eq!(after[32..64], before[32..64], "the relay key is the home's, kept");
    assert!(!machine.folder(SESSION).exists());
}

#[test]
fn only_an_owners_device_adds_a_device_to_the_chat() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::opening(&machine, SESSION);
    let mut cy = Device::new(&machine, false);
    ana.let_in(&machine, SESSION, &mut cy);
    let dee = Device::new(&machine, false);
    // A member's add, with a key package Dee gave it some other way, is
    // one no owner let in: refused, nothing held.
    let add = cy.adding(&dee);
    assert_eq!(cy.post(&machine, SESSION, add), Err(ChatRefusal::OwnersOnly));
    assert!(!machine.look(SESSION, &ana.key).status.open().cloned().unwrap().devices.contains(&dee.key));
    assert!(machine.look(SESSION, &dee.key).items.is_empty(), "no welcome for Dee");
}
