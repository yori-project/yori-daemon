//! What each person has read, and each device's role, as a chat's status
//! tells them.

use super::room::{Device, Machine, ROOMY, SESSION};
use yori_proto::{ChatDevice, ChatInfo, Role};

fn info(machine: &Machine, device: &ChatDevice) -> ChatInfo {
    machine.look(SESSION, device).status.open().cloned().expect("an open chat")
}

fn unread(machine: &Machine, device: &ChatDevice) -> u64 {
    info(machine, device).unread
}

/// Ana, an owner's device, opens the chat and lets in Ben, a member.
fn two(machine: &Machine) -> (Device, Device) {
    let mut ana = Device::opening(machine, SESSION);
    let mut ben = Device::new(machine, false);
    ana.let_in(machine, SESSION, &mut ben);
    ben.take_all(machine, SESSION);
    (ana, ben)
}

#[test]
fn each_device_is_told_with_its_role_and_a_person_counts_only_others_messages() {
    let machine = Machine::new(ROOMY);
    let (mut ana, mut ben) = two(&machine);
    let mut waits = Device::new(&machine, false);
    machine.relays.give_key_packages(SESSION, waits.key, vec![waits.key_package().into()]).unwrap().unwrap();
    let roles = info(&machine, &ben.key).roles;
    assert_eq!(roles, [(ana.key, Role::Owner), (ben.key, Role::Editor), (waits.key, Role::Editor)]);

    ana.say(&machine, SESSION, "one");
    ana.say(&machine, SESSION, "two");
    ben.say(&machine, SESSION, "three");
    assert_eq!(unread(&machine, &ben.key), 2, "his own isn't his to read");
    assert_eq!(unread(&machine, &ana.key), 1);

    // Let in after them: what was said before isn't counted for him.
    ana.let_in(&machine, SESSION, &mut waits);
    assert_eq!(unread(&machine, &waits.key), 0);
    ana.say(&machine, SESSION, "four");
    assert_eq!(unread(&machine, &waits.key), 1);
}

#[test]
fn a_read_counts_what_came_after_it_on_every_device_of_the_person_and_is_never_lowered() {
    let machine = Machine::new(ROOMY);
    let (mut ana, mut ben) = two(&machine);
    let mut laptop = Device::new(&machine, true);
    ana.let_in(&machine, SESSION, &mut laptop);
    ben.take_all(&machine, SESSION);
    let chat = machine.chat_id(SESSION);
    let first = ben.say(&machine, SESSION, "one");
    let last = ben.say(&machine, SESSION, "two");
    assert_eq!((unread(&machine, &ana.key), unread(&machine, &laptop.key)), (2, 2), "one person, one count");

    machine.relays.read(SESSION, &laptop.key, &chat, first).unwrap().unwrap();
    assert_eq!((unread(&machine, &ana.key), unread(&machine, &laptop.key)), (1, 1), "read on the laptop goes on both");
    machine.relays.read(SESSION, &ana.key, &chat, first - 1).unwrap().unwrap();
    assert_eq!(unread(&machine, &ana.key), 1, "never lowered");
    machine.relays.read(SESSION, &ana.key, b"another chat", last).unwrap().unwrap();
    assert_eq!(unread(&machine, &ana.key), 1, "another chat's read changes nothing");
    machine.relays.read(SESSION, &ana.key, &chat, u64::MAX).unwrap().unwrap();
    assert_eq!(unread(&machine, &ana.key), 0, "held to the last order");
    assert_eq!(unread(&machine, &ben.key), 0, "nothing of his own to read");
}

#[test]
fn what_each_person_read_is_kept_across_a_restart() {
    let machine = Machine::new(ROOMY);
    let (mut ana, mut ben) = two(&machine);
    ana.say(&machine, SESSION, "one");
    ana.say(&machine, SESSION, "two");
    ben.take_all(&machine, SESSION);
    let machine = machine.restarted(ROOMY);
    assert_eq!(unread(&machine, &ben.key), 2);
    let chat = machine.chat_id(SESSION);
    machine.relays.read(SESSION, &ben.key, &chat, u64::MAX).unwrap().unwrap();
    let machine = machine.restarted(ROOMY);
    assert_eq!(unread(&machine, &ben.key), 0);
    ana.say(&machine, SESSION, "three");
    assert_eq!(unread(&machine, &ben.key), 1);
}
