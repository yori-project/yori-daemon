//! A device that says it can't follow the chat: taken
//! as behind, of its own connection's device alone (D3), for an epoch at
//! or after the one it was last let in at and at or before the chat's;
//! asked out, and let in again once its hold ends; noted with who signed
//! a commit once two or more devices report it; a `Commit` report of an
//! epoch no commit is remembered for refused `CommitUnknown`.

use super::room::{Device, Machine, ROOMY, SESSION};
use crate::chat_relay::Bounds;
use yori_chat::{ProposedChange, Proposer, Received};
use yori_proto::{CannotFollow, ChatRefusal, ChatStanding};

/// A minute, in milliseconds: the first re-add hold.
pub const MINUTE: u64 = 60 * 1000;

/// How many times `took` holds the relay's request to remove `device`.
pub fn asked_out(took: &[Received], device: &Device) -> usize {
    let asks = |received: &&Received| {
        matches!(received, Received::Proposal(p) if p.by == Proposer::Relay
            && matches!(&p.change, ProposedChange::Remove(removed) if *removed.device().as_bytes() == device.key))
    };
    took.iter().filter(asks).count()
}

/// Ana, an owner's device, opened the chat and let Ben and Cy in.
pub fn three(machine: &Machine) -> (Device, Device, Device) {
    let mut ana = Device::opening(machine, SESSION);
    let (mut ben, mut cy) = (Device::new(machine, false), Device::new(machine, false));
    ana.let_in(machine, SESSION, &mut ben);
    ana.let_in(machine, SESSION, &mut cy);
    ben.take_all(machine, SESSION);
    (ana, ben, cy)
}

/// `owner`, an owner's device, commits a change: the add of a device
/// that never joins (no commit may carry nothing). The epoch its
/// commit was made in.
pub fn commit_in(machine: &Machine, owner: &mut Device) -> u64 {
    let epoch = machine.epoch(SESSION);
    let add = owner.adding(&Device::new(machine, false));
    owner.post(machine, SESSION, add).unwrap();
    epoch
}

/// `member`, a device of no owner's, commits a change: the removal of a
/// device `owner` let in for it, which lost its role and which the relay
/// asked out. The epoch its commit was made in.
pub fn member_commit_in(machine: &Machine, owner: &mut Device, member: &mut Device) -> u64 {
    let mut spare = Device::new(machine, false);
    owner.let_in(machine, SESSION, &mut spare);
    machine.take_role(&spare.key);
    machine.relays.tend();
    member.take_all(machine, SESSION);
    let epoch = machine.epoch(SESSION);
    member.commit(machine, SESSION).unwrap();
    epoch
}

#[test]
fn a_device_that_cant_take_a_commit_is_asked_out_held_back_and_let_in_again_and_says_so_of_itself_alone() {
    let machine = Machine::new(ROOMY);
    let (mut ana, ben, mut cy) = three(&machine);
    cy.take_all(&machine, SESSION);
    // Ana changes the chat; Ben's client can't take her commit (what it
    // seals to him doesn't open), and says so. Nobody else is touched.
    let epoch = commit_in(&machine, &mut ana);
    ana.take_all(&machine, SESSION);
    assert_eq!(machine.report(&ben.key, epoch, CannotFollow::Commit), Ok(()));
    assert_eq!(machine.standing(SESSION, &ben.key), Some(ChatStanding::Behind));
    assert_eq!(machine.standing(SESSION, &cy.key), Some(ChatStanding::Inside));
    // The chat is asked to remove him, and the first client there commits it.
    assert_eq!(asked_out(&ana.take_all(&machine, SESSION), &ben), 1);
    assert!(ana.commit(&machine, SESSION).is_ok());
    ana.take_all(&machine, SESSION);
    assert_eq!(machine.standing(SESSION, &ben.key), Some(ChatStanding::Outside { key_packages: 0 }));
    // Held back a minute, then let in again as any device is.
    let mut ben = ben.afresh(&machine);
    machine.relays.give_key_packages(SESSION, ben.key, vec![ben.key_package().into()]).unwrap().unwrap();
    let held = machine.relays.take_key_package(SESSION, &ana.key, &ben.key).unwrap();
    assert_eq!(held, Err(ChatRefusal::HeldBack { remaining: MINUTE }));
    machine.clock.advance(MINUTE);
    ana.let_in(&machine, SESSION, &mut ben);
    cy.take_all(&machine, SESSION);
    ana.say(&machine, SESSION, "welcome back");
    let took = ben.take_all(&machine, SESSION);
    assert!(matches!(&took[..], [Received::Message(said)] if said.text().as_str() == "welcome back"), "{took:?}");
    // A device not in the chat says nothing of it.
    let dee = Device::new(&machine, false);
    assert_eq!(machine.report(&dee.key, epoch, CannotFollow::Commit), Err(ChatRefusal::NotInChat { device: dee.key }));
}

#[test]
fn several_devices_that_cant_take_one_commit_are_noted_with_who_made_it_and_how_many() {
    let machine = Machine::new(ROOMY);
    let (mut ana, ben, cy) = three(&machine);
    let epoch = commit_in(&machine, &mut ana);
    machine.report(&ben.key, epoch, CannotFollow::Commit).unwrap();
    let noted =
        || machine.logged.lock().unwrap().iter().filter(|line| line.contains("couldn't take the commit")).count();
    assert_eq!(noted(), 0, "one device alone is noted nothing");
    // Said again by the same device, now behind: changes nothing.
    machine.report(&ben.key, epoch, CannotFollow::Commit).unwrap();
    assert_eq!(noted(), 0);
    machine.report(&cy.key, epoch, CannotFollow::Commit).unwrap();
    let logged = machine.logged.lock().unwrap().join("\n");
    let maker = yori_net::key::fingerprint(&ana.key).to_string();
    let noted = format!("2 devices couldn't take the commit of epoch {epoch}, which device {maker} made");
    assert!(logged.contains(&noted) && logged.contains(&format!("#{SESSION:016x}")), "{logged}");
}

#[test]
fn a_report_from_before_the_device_was_let_in_again_or_of_an_epoch_to_come_changes_nothing() {
    let machine = Machine::new(ROOMY);
    let (mut ana, ben, mut cy) = three(&machine);
    cy.take_all(&machine, SESSION);
    let before = commit_in(&machine, &mut ana);
    ana.take_all(&machine, SESSION);
    // Ben is asked out for it, and let in again once his hold ends.
    machine.report(&ben.key, before, CannotFollow::Commit).unwrap();
    ana.take_all(&machine, SESSION);
    ana.commit(&machine, SESSION).unwrap();
    ana.take_all(&machine, SESSION);
    machine.clock.advance(MINUTE);
    let mut ben = ben.afresh(&machine);
    ana.let_in(&machine, SESSION, &mut ben);
    // A second client of ben's home says it again, late: nothing changes.
    assert_eq!(machine.report(&ben.key, before, CannotFollow::Commit), Ok(()));
    assert_eq!(machine.standing(SESSION, &ben.key), Some(ChatStanding::Inside));
    // Nor of an epoch the chat hasn't reached.
    assert_eq!(machine.report(&cy.key, 1_000, CannotFollow::Missed), Ok(()));
    assert_eq!(machine.standing(SESSION, &cy.key), Some(ChatStanding::Inside));
}

#[test]
fn a_commit_report_of_an_epoch_no_commit_is_remembered_for_is_refused_and_taken_when_said_as_missed() {
    // Room for every commit and welcome held for Cy while it is away.
    let machine = Machine::new(Bounds { chat_items: 1_000, ..ROOMY });
    let (mut ana, mut ben, cy) = three(&machine);
    // Ben's commit, which Cy's device can't take; then many more while it
    // is away, past what the relay remembers.
    let broken = member_commit_in(&machine, &mut ana, &mut ben);
    ben.take_all(&machine, SESSION);
    ana.take_all(&machine, SESSION);
    let extra = Device::new(&machine, false);
    for _ in 0..35 {
        let add = ana.adding(&extra);
        ana.post(&machine, SESSION, add).unwrap();
        ana.take_all(&machine, SESSION);
        let removal = ana.removing(&extra.key);
        ana.post(&machine, SESSION, removal).unwrap();
        ana.take_all(&machine, SESSION);
    }
    assert_eq!(machine.report(&cy.key, broken, CannotFollow::Commit), Err(ChatRefusal::CommitUnknown));
    assert_eq!(machine.standing(SESSION, &cy.key), Some(ChatStanding::Inside), "changed by a refused report");
    assert_eq!(machine.report(&cy.key, broken, CannotFollow::Missed), Ok(()));
    assert_eq!(machine.standing(SESSION, &cy.key), Some(ChatStanding::Behind));
}

#[test]
fn a_chat_no_owners_device_can_follow_ends_and_one_opened_afresh_lets_the_others_in_again() {
    let machine = Machine::new(ROOMY);
    let (mut ana, mut ben, mut cy) = three(&machine);
    cy.take_all(&machine, SESSION);
    // Ben's commit: Ana's, the only owner's, can't take it.
    let epoch = member_commit_in(&machine, &mut ana, &mut ben);
    ben.take_all(&machine, SESSION);
    cy.take_all(&machine, SESSION);
    machine.report(&ana.key, epoch, CannotFollow::Commit).unwrap();
    // Nobody left in it may let anyone in: the chat ends, saying why. One
    // device's word names nobody.
    assert_eq!(machine.standing(SESSION, &cy.key), None, "the session has no chat");
    let logged = machine.logged.lock().unwrap().join("\n");
    let maker = yori_net::key::fingerprint(&ben.key).to_string();
    let why = format!(
        "an owner's device said it couldn't follow it (the commit of epoch {epoch}); no other device in it is an owner's"
    );
    assert!(logged.contains("no owner's device") && logged.contains(&why), "{logged}");
    assert!(!logged.contains(&maker), "{logged}");
    // An owner's device opens a new one, and lets the others in again.
    let mut ana = ana.afresh(&machine);
    let fresh = ana.home_create(&machine);
    assert_eq!(machine.relays.open(SESSION, ana.key, &fresh).unwrap(), Ok(()));
    let (mut ben, mut cy) = (ben.afresh(&machine), cy.afresh(&machine));
    ana.let_in(&machine, SESSION, &mut ben);
    ana.let_in(&machine, SESSION, &mut cy);
    ben.take_all(&machine, SESSION);
    ana.say(&machine, SESSION, "afresh");
    let took = cy.take_all(&machine, SESSION);
    assert!(matches!(&took[..], [Received::Message(said)] if said.text().as_str() == "afresh"), "{took:?}");
}

#[test]
fn what_a_client_still_on_a_chat_that_ended_says_changes_nothing_of_the_one_opened_afresh() {
    let machine = Machine::new(ROOMY);
    let (mut ana, mut ben, _cy) = three(&machine);
    // Ben's commit ends the chat: Ana's, the only owner's, can't take it.
    let epoch = member_commit_in(&machine, &mut ana, &mut ben);
    let ended = machine.chat_id(SESSION);
    machine.report(&ana.key, epoch, CannotFollow::Commit).unwrap();
    assert_eq!(machine.standing(SESSION, &ben.key), None);
    // Ana's device opens it afresh and adds Ben again.
    let mut ana = ana.afresh(&machine);
    let fresh = ana.home_create(&machine);
    machine.relays.open(SESSION, ana.key, &fresh).unwrap().unwrap();
    let ben_again = ben.afresh(&machine);
    machine.relays.give_key_packages(SESSION, ben.key, vec![ben_again.key_package().into()]).unwrap().unwrap();
    let add = ana.adding(&ben_again);
    ana.post(&machine, SESSION, add).unwrap();
    ana.take_all(&machine, SESSION);
    // A client of Ben's home still finishing the old chat says it took
    // far into that one, and can't follow it: the new chat's welcome is
    // still Ben's.
    machine.relays.taken(SESSION, &ben.key, &ended, 57).unwrap().unwrap();
    machine.relays.cannot_follow(SESSION, &ben.key, &ended, (epoch, CannotFollow::Commit)).unwrap().unwrap();
    assert!(matches!(machine.standing(SESSION, &ben.key), Some(ChatStanding::Joining { .. })), "not behind in the new");
    let welcome = |look: &crate::chat_relay::Look| {
        look.items.iter().any(|item| matches!(item.what, yori_proto::ChatPassed::Welcome(_)))
    };
    assert!(welcome(&machine.look(SESSION, &ben.key)), "the welcome went");
}

#[test]
fn a_chat_that_ends_for_more_than_one_reason_says_what_was_seen_of_each_naming_no_signer_for_other_kinds() {
    let machine = Machine::new(ROOMY);
    let (mut ana, mut ben, _cy) = three(&machine);
    let mut bo = Device::new(&machine, true);
    ana.let_in(&machine, SESSION, &mut bo);
    ben.take_all(&machine, SESSION);
    // Ana's device says it missed something; then Bo, the other owner,
    // loses the role: nobody left may let anyone in.
    let epoch = machine.epoch(SESSION);
    machine.report(&ana.key, epoch, CannotFollow::Missed).unwrap();
    assert!(machine.standing(SESSION, &ben.key).is_some(), "Bo's device still follows it");
    machine.take_role(&bo.key);
    machine.relays.tend();
    assert_eq!(machine.standing(SESSION, &ben.key), None, "the chat ended");
    let logged = machine.logged.lock().unwrap().join("\n");
    let why = "an owner's device said it couldn't follow it (it missed something); no other device in it is an owner's";
    assert!(logged.contains(why), "{logged}");
    assert!(!logged.contains("made"), "{logged}");
}

#[test]
fn a_chat_that_ends_as_its_owners_couldnt_take_a_commit_several_reported_names_who_signed_it() {
    let machine = Machine::new(ROOMY);
    let (mut ana, mut ben, mut cy) = three(&machine);
    let epoch = member_commit_in(&machine, &mut ana, &mut ben);
    ben.take_all(&machine, SESSION);
    cy.take_all(&machine, SESSION);
    machine.report(&cy.key, epoch, CannotFollow::Commit).unwrap();
    machine.report(&ana.key, epoch, CannotFollow::Commit).unwrap();
    let logged = machine.logged.lock().unwrap().join("\n");
    let maker = yori_net::key::fingerprint(&ben.key).to_string();
    let why = format!("which device {maker} made and 2 devices said they couldn't take");
    assert!(logged.contains(&why), "{logged}");
}

#[test]
fn a_device_a_commit_added_is_joining_until_it_takes_its_welcome() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::opening(&machine, SESSION);
    let mut ben = Device::new(&machine, false);
    machine.relays.give_key_packages(SESSION, ben.key, vec![ben.key_package().into()]).unwrap().unwrap();
    let add = ana.adding(&ben);
    ana.post(&machine, SESSION, add).unwrap();
    let epoch = machine.epoch(SESSION);
    assert_eq!(machine.standing(SESSION, &ben.key), Some(ChatStanding::Joining { epoch }));
    ben.take_all(&machine, SESSION);
    assert_eq!(machine.standing(SESSION, &ben.key), Some(ChatStanding::Inside));
}
