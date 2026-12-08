//! Re-add holds: a device
//! taken as behind on its own report is held back from being let in
//! again, a minute, then twice as long each time, its key packages given
//! to no asker and itself not listed as waiting; a bad committer's victims
//! have that undone once two report its commit, after a restart or once a
//! hold ended too; a hold is read back no longer than its own length.

use super::reports::{MINUTE, member_commit_in, three};
use super::room::{Device, Machine, ROOMY, SESSION};
use crate::chat_relay::Bounds;
use yori_chat::Clock as _;
use yori_proto::{CannotFollow, ChatDevice, ChatRefusal, ChatStanding, HeldBack};

/// `device`'s re-add hold as the status says: the milliseconds left.
fn held_back(machine: &Machine, device: &ChatDevice) -> Option<u64> {
    let info = machine.look(SESSION, &[0; 32]).status.open().cloned().expect("a chat");
    info.held_back.iter().find(|held| held.device == *device).map(|held| held.remaining)
}

fn waiting(machine: &Machine, device: &ChatDevice) -> bool {
    machine.look(SESSION, &[0; 32]).status.open().cloned().expect("a chat").waiting.contains(device)
}

fn next_wait(machine: &Machine, device: &ChatDevice) -> Option<u64> {
    machine.relays.inner.lock().unwrap().chats[&SESSION].next_wait(device)
}

/// What is left of `device`'s hold, listed or not (one in the chat still,
/// behind, isn't listed).
fn hold_left(machine: &Machine, device: &ChatDevice) -> Option<u64> {
    machine.relays.inner.lock().unwrap().chats[&SESSION].hold_left(device)
}

/// `device`, asked out of the chat, is taken out by Ana's commit, gives
/// key packages as a new client of its home, and is let in again by Ana
/// with the one the relay gives her, once its hold allows: the device as
/// it is let in.
fn out_and_back(machine: &Machine, ana: &mut Device, device: &Device) -> Device {
    ana.take_all(machine, SESSION);
    ana.commit(machine, SESSION).unwrap();
    ana.take_all(machine, SESSION);
    let mut back = device.afresh(machine);
    machine.relays.give_key_packages(SESSION, back.key, vec![back.key_package().into()]).unwrap().unwrap();
    if let Some(left) = held_back(machine, &back.key) {
        machine.clock.advance(left);
    }
    let package = machine.relays.take_key_package(SESSION, &ana.key, &back.key).unwrap().unwrap();
    let add = ana.adding_with(&package, &back);
    ana.post(machine, SESSION, add).unwrap();
    ana.take_all(machine, SESSION);
    back.take_all(machine, SESSION);
    back
}

#[test]
fn a_home_that_can_never_join_its_welcome_is_let_in_again_at_one_two_four_minutes_never_faster() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::opening(&machine, SESSION);
    let mut ben = Device::new(&machine, false);
    // Held back for nothing at first, then for the hold its last report made.
    for minutes in [0, 1, 2, 4] {
        ben = ben.afresh(&machine);
        machine.relays.give_key_packages(SESSION, ben.key, vec![ben.key_package().into()]).unwrap().unwrap();
        if minutes > 0 {
            // Held back: given to no asker, listed apart, never waiting.
            let held = Err(ChatRefusal::HeldBack { remaining: minutes * MINUTE });
            assert_eq!(machine.relays.take_key_package(SESSION, &ana.key, &ben.key).unwrap(), held);
            assert_eq!((held_back(&machine, &ben.key), waiting(&machine, &ben.key)), (Some(minutes * MINUTE), false));
            machine.clock.advance(minutes * MINUTE - 1);
            assert!(machine.relays.take_key_package(SESSION, &ana.key, &ben.key).unwrap().is_err(), "let in early");
            machine.clock.advance(1);
        }
        assert!(waiting(&machine, &ben.key), "not waiting once its hold ended");
        let package = machine.relays.take_key_package(SESSION, &ana.key, &ben.key).unwrap().unwrap();
        let add = ana.adding_with(&package, &ben);
        ana.post(&machine, SESSION, add).unwrap();
        // Its welcome never joins: it says so, and is asked out.
        let joining = machine.epoch(SESSION);
        assert_eq!(machine.standing(SESSION, &ben.key), Some(ChatStanding::Joining { epoch: joining }));
        assert_eq!(machine.report(&ben.key, joining, CannotFollow::Welcome), Ok(()));
        assert_eq!(machine.standing(SESSION, &ben.key), Some(ChatStanding::Behind));
        ana.take_all(&machine, SESSION);
        ana.commit(&machine, SESSION).unwrap();
        ana.take_all(&machine, SESSION);
    }
}

#[test]
fn two_victims_of_one_bad_committer_have_their_holds_undone_once_the_second_report_fires_the_note() {
    for restarted_between in [false, true] {
        let mut machine = Machine::new(ROOMY);
        let (mut ana, mut ben, cy) = three(&machine);
        let mut dee = Device::new(&machine, false);
        ana.let_in(&machine, SESSION, &mut dee);
        // Cy reported once before, so its next hold is two minutes.
        machine.report(&cy.key, machine.epoch(SESSION), CannotFollow::Missed).unwrap();
        let cy = out_and_back(&machine, &mut ana, &cy);
        dee.take_all(&machine, SESSION);
        ben.take_all(&machine, SESSION);
        // Ben's commit, which neither Cy nor Dee can take: neither says
        // anything past it taken.
        let bad = member_commit_in(&machine, &mut ana, &mut ben);
        machine.report(&cy.key, bad, CannotFollow::Commit).unwrap();
        assert_eq!((hold_left(&machine, &cy.key), next_wait(&machine, &cy.key)), (Some(2 * MINUTE), Some(4 * MINUTE)));
        if restarted_between {
            machine = machine.restarted(ROOMY);
        }
        machine.clock.advance(20_000);
        machine.report(&dee.key, bad, CannotFollow::Commit).unwrap();
        // Each one's lengthening undone: a minute from its hold's start,
        // its next wait back to what it was before its report.
        assert_eq!((hold_left(&machine, &cy.key), next_wait(&machine, &cy.key)), (Some(40_000), Some(2 * MINUTE)));
        assert_eq!((hold_left(&machine, &dee.key), next_wait(&machine, &dee.key)), (Some(MINUTE), Some(MINUTE)));
    }
}

#[test]
fn a_second_report_of_a_bad_commit_after_the_first_victims_hold_ended_still_undoes_its_lengthening() {
    let machine = Machine::new(ROOMY);
    let (mut ana, mut ben, mut cy) = three(&machine);
    let mut dee = Device::new(&machine, false);
    ana.let_in(&machine, SESSION, &mut dee);
    cy.take_all(&machine, SESSION);
    ben.take_all(&machine, SESSION);
    let bad = member_commit_in(&machine, &mut ana, &mut ben);
    machine.report(&cy.key, bad, CannotFollow::Commit).unwrap();
    machine.clock.advance(5 * MINUTE);
    assert_eq!((hold_left(&machine, &cy.key), next_wait(&machine, &cy.key)), (None, Some(2 * MINUTE)));
    machine.report(&dee.key, bad, CannotFollow::Commit).unwrap();
    assert_eq!((hold_left(&machine, &cy.key), next_wait(&machine, &cy.key)), (None, Some(MINUTE)));
}

#[test]
fn a_hold_read_back_after_the_clock_went_back_an_hour_is_no_longer_than_its_own_length() {
    let machine = Machine::new(ROOMY);
    let (_ana, ben, _cy) = three(&machine);
    machine.report(&ben.key, machine.epoch(SESSION), CannotFollow::NoState).unwrap();
    machine.clock.go_back(60 * MINUTE);
    let machine = machine.restarted(ROOMY);
    assert_eq!(hold_left(&machine, &ben.key), Some(MINUTE), "longer than its own length");
    machine.clock.advance(MINUTE);
    assert_eq!(hold_left(&machine, &ben.key), None, "a minute on from when it was read back");
}

#[test]
fn a_hold_that_ends_wakes_its_chat_and_one_whose_device_loses_its_role_goes() {
    let machine = Machine::new(ROOMY);
    let (mut ana, ben, cy) = three(&machine);
    let start = machine.clock.now().unix_millis();
    machine.report(&ben.key, machine.epoch(SESSION), CannotFollow::NoState).unwrap();
    let (_, next) = machine.relays.holds_ended(start);
    assert_eq!(next, Some(start + MINUTE), "the hold's end to wake at");
    let mut woken = machine.relays.changes(SESSION);
    woken.borrow_and_update();
    machine.clock.advance(MINUTE);
    machine.relays.holds_ended(start);
    assert!(woken.has_changed().unwrap(), "the chat wasn't woken as the hold ended");
    // Cy reports, and loses its role: its hold goes with it.
    machine.report(&cy.key, machine.epoch(SESSION), CannotFollow::NoState).unwrap();
    ana.take_all(&machine, SESSION);
    machine.take_role(&cy.key);
    machine.relays.tend();
    machine.give_role(cy.key, false);
    let cy = cy.afresh(&machine);
    machine.relays.give_key_packages(SESSION, cy.key, vec![cy.key_package().into()]).unwrap().unwrap();
    assert!(machine.relays.take_key_package(SESSION, &ana.key, &cy.key).unwrap().is_ok(), "held back still");
}

#[test]
fn a_held_device_still_counts_against_those_that_may_wait() {
    let machine = Machine::new(Bounds { waiting: 1, ..ROOMY });
    let (mut ana, ben, _cy) = three(&machine);
    machine.report(&ben.key, machine.epoch(SESSION), CannotFollow::NoState).unwrap();
    ana.take_all(&machine, SESSION);
    ana.commit(&machine, SESSION).unwrap();
    let ben = ben.afresh(&machine);
    machine.relays.give_key_packages(SESSION, ben.key, vec![ben.key_package().into()]).unwrap().unwrap();
    let info = machine.look(SESSION, &ben.key).status.open().cloned().unwrap();
    assert_eq!(info.you, ChatStanding::Outside { key_packages: 1 }, "its own key packages counted");
    assert_eq!(info.held_back, [HeldBack { device: ben.key, remaining: MINUTE }]);
    let dee = Device::new(&machine, false);
    let refused = machine.relays.give_key_packages(SESSION, dee.key, vec![dee.key_package().into()]).unwrap();
    assert_eq!(refused, Err(ChatRefusal::TooManyWaiting { most: 1 }));
}

#[test]
fn a_taken_said_by_a_device_already_behind_keeps_its_next_wait() {
    let machine = Machine::new(ROOMY);
    let (mut ana, ben, _cy) = three(&machine);
    let said = ana.say(&machine, SESSION, "past ben's welcome");
    machine.report(&ben.key, machine.epoch(SESSION), CannotFollow::NoState).unwrap();
    let lengthened = next_wait(&machine, &ben.key);
    assert_eq!(lengthened, Some(2 * MINUTE));
    // What it said before its report arrives after it.
    let chat = machine.chat_id(SESSION);
    machine.relays.taken(SESSION, &ben.key, &chat, said).unwrap().unwrap();
    assert_eq!(next_wait(&machine, &ben.key), lengthened, "a device behind had its wait reset");
}
