use super::MOST_LETTERS;
use crate::key::{DeviceKey, PublicKey};
use crate::trust::{Gives, Trust};
use yori_proto::letter::{Covers, Letter};

fn key() -> PublicKey {
    DeviceKey::generate().unwrap().public()
}

/// A store dialing one machine: it, and its key.
fn dialing() -> (Trust, PublicKey) {
    let mut trust = Trust::default();
    let machine = key();
    trust.add_machine(machine, "studio", &["studio".into()], Gives::Owner, 1).unwrap();
    (trust, machine)
}

fn letters(trust: &Trust, machine: &PublicKey) -> Vec<Letter> {
    trust.machine(machine).unwrap().let_in.iter().filter_map(|kept| kept.letter()).collect()
}

#[test]
fn a_machine_recorded_again_without_a_letter_keeps_every_letter_and_one_removed_forgets_them() {
    let (mut trust, machine) = dialing();
    let laptop = key();
    assert!(trust.keep_letter(&machine, laptop, Covers::Every).unwrap());
    assert!(!trust.keep_letter(&machine, laptop, Covers::Every).unwrap(), "the same letter changes nothing");
    trust.add_machine(machine, "studio", &["studio".into()], Gives::Owner, 2).unwrap();
    assert_eq!(letters(&trust, &machine).len(), 1, "a record without a letter erased one");
    trust.remove_machine(&machine).unwrap();
    trust.add_machine(machine, "studio", &["studio".into()], Gives::Owner, 3).unwrap();
    assert!(letters(&trust, &machine).is_empty(), "a machine removed kept its letters");
}

#[test]
fn whether_a_letter_is_the_machines_own_device_is_decided_from_its_record() {
    let (mut trust, machine) = dialing();
    trust.keep_letter(&machine, machine, Covers::Session(7)).unwrap();
    trust.keep_letter(&machine, key(), Covers::Session(8)).unwrap();
    let own: Vec<bool> = letters(&trust, &machine).iter().map(|letter| letter.machine_itself).collect();
    assert_eq!(own, [true, false]);
}

#[test]
fn a_newer_letter_replaces_the_older_for_its_sessions_and_the_oldest_sessions_goes_past_the_most() {
    let (mut trust, machine) = dialing();
    let (first, second) = (key(), key());
    trust.keep_letter(&machine, first, Covers::Every).unwrap();
    trust.keep_letter(&machine, first, Covers::Session(1)).unwrap();
    trust.keep_letter(&machine, second, Covers::Session(1)).unwrap();
    trust.keep_letter(&machine, second, Covers::Every).unwrap();
    let kept: Vec<([u8; 32], Covers)> =
        letters(&trust, &machine).iter().map(|letter| (letter.device, letter.covers)).collect();
    assert_eq!(kept, [(*second.as_bytes(), Covers::Session(1)), (*second.as_bytes(), Covers::Every)]);
    // Past the most, the oldest session's letter goes, never every session's.
    for session in 2..=u64::try_from(MOST_LETTERS).unwrap() {
        trust.keep_letter(&machine, first, Covers::Session(session)).unwrap();
    }
    let kept = letters(&trust, &machine);
    assert_eq!(kept.len(), MOST_LETTERS);
    assert!(kept.iter().any(|letter| letter.covers == Covers::Every));
    assert!(!kept.iter().any(|letter| letter.covers == Covers::Session(1)), "the oldest session's stayed");
}

#[test]
fn a_letter_learned_again_is_the_newest_so_the_oldest_session_goes_past_the_most_not_it() {
    let (mut trust, machine) = dialing();
    let laptop = key();
    trust.keep_letter(&machine, laptop, Covers::Session(1)).unwrap();
    trust.keep_letter(&machine, laptop, Covers::Session(2)).unwrap();
    // Session 1's letter, learned again: the newest now.
    assert!(trust.keep_letter(&machine, laptop, Covers::Session(1)).unwrap(), "learned again, kept as it was");
    for session in 3..=u64::try_from(MOST_LETTERS).unwrap() + 1 {
        trust.keep_letter(&machine, laptop, Covers::Session(session)).unwrap();
    }
    let kept = letters(&trust, &machine);
    assert!(kept.iter().any(|letter| letter.covers == Covers::Session(1)), "the letter learned again went");
    assert!(!kept.iter().any(|letter| letter.covers == Covers::Session(2)), "the oldest session's stayed");
}
