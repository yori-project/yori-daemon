//! What a post may be: no message is ordered in an
//! epoch in which the relay's own request to remove a device waits for a
//! commit (`CommitFirst`), so the device asked out never takes one sealed
//! there; and a commit that adds, removes and carries nothing is refused
//! from any device (`EmptyCommit`), leaving the epoch as it was.

use super::reports::three;
use super::room::{Machine, ROOMY, SESSION, orders};
use yori_proto::{ChatPost, ChatRefusal};

#[test]
fn a_message_sealed_while_a_removal_waits_is_refused_then_ordered_after_its_commit_never_for_the_removed() {
    let machine = Machine::new(ROOMY);
    let (mut ana, mut ben, cy) = three(&machine);
    ana.take_all(&machine, SESSION);
    let epoch = machine.epoch(SESSION);
    // Sealed before Ana's client took the request, which came meanwhile.
    let sealed = ana.seal("while cy is asked out");
    machine.take_role(&cy.key);
    machine.relays.tend();
    assert_eq!(ana.post(&machine, SESSION, ChatPost::ToChat(sealed)), Err(ChatRefusal::CommitFirst { epoch }));
    // Ben commits the removal; Ana seals it again in the epoch after.
    ben.take_all(&machine, SESSION);
    let removal = ben.commit(&machine, SESSION).unwrap();
    ana.take_all(&machine, SESSION);
    assert_eq!(machine.epoch(SESSION), epoch + 1);
    let said = ana.say(&machine, SESSION, "while cy is asked out");
    let cys = orders(&machine.look(SESSION, &cy.key));
    assert!(cys.iter().all(|order| *order <= removal), "cy is owed {cys:?}, past the removal at {removal}");
    assert!(said > removal);
}

#[test]
fn a_commit_that_carries_nothing_is_refused_from_any_device_and_a_message_sealed_meanwhile_is_ordered() {
    let machine = Machine::new(ROOMY);
    let (mut ana, mut ben, _cy) = three(&machine);
    let epoch = machine.epoch(SESSION);
    let sealed = ben.seal("sealed before the empty commits");
    assert_eq!(ben.commit(&machine, SESSION), Err(ChatRefusal::EmptyCommit), "a member's");
    assert_eq!(ana.commit(&machine, SESSION), Err(ChatRefusal::EmptyCommit), "an owner's");
    assert_eq!(machine.epoch(SESSION), epoch);
    assert!(ben.post(&machine, SESSION, ChatPost::ToChat(sealed)).is_ok());
}
