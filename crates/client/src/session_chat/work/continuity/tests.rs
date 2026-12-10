use super::{Welcome, Welcomed, welcomed};
use crate::session_chat::folder::sessions::known::{Accepted, Known};

const MACHINE: [u8; 32] = [1; 32];
const LETTER: [u8; 32] = [2; 32];
const SEEN: [u8; 32] = [3; 32];
const STRANGER: [u8; 32] = [4; 32];

fn welcome(adder: [u8; 32], was_in_a_chat: bool) -> Welcome<'static> {
    Welcome { chat: &[9; 32], adder, machine: MACHINE, was_in_a_chat, letter: Some(LETTER), accepted_now: false }
}

fn known() -> Known {
    Known { chat: vec![9; 32], devices: vec![SEEN, MACHINE], accepted: vec![] }
}

#[test]
fn a_first_chat_is_joined_from_the_letter_and_a_later_one_from_a_device_seen_in_the_latest() {
    assert_eq!(welcomed(&welcome(LETTER, false), &Known::default()), Welcomed::Joined { accepted: false });
    assert_eq!(welcomed(&welcome(SEEN, false), &known()), Welcomed::Offered { the_machine: false }, "not its letter");
    assert_eq!(welcomed(&welcome(SEEN, true), &known()), Welcomed::Joined { accepted: false });
    assert_eq!(welcomed(&welcome(LETTER, true), &known()), Welcomed::Offered { the_machine: false }, "not seen there");
    assert_eq!(welcomed(&welcome(STRANGER, true), &known()), Welcomed::Offered { the_machine: false });
}

#[test]
fn the_machines_own_welcome_is_always_offered_apart_and_a_persons_word_lets_in_that_one_alone() {
    let mut machine = welcome(MACHINE, true);
    assert_eq!(welcomed(&machine, &known()), Welcomed::Offered { the_machine: true }, "though seen in the latest chat");
    let accepted = Known { accepted: vec![Accepted { chat: vec![9; 32], devices: vec![MACHINE] }], ..known() };
    assert_eq!(welcomed(&machine, &accepted), Welcomed::Offered { the_machine: true }, "never kept as known");
    machine.accepted_now = true;
    assert_eq!(welcomed(&machine, &known()), Welcomed::Joined { accepted: true });
    // Any other device a person accepted for that chat is joined from.
    let accepted = Known { accepted: vec![Accepted { chat: vec![9; 32], devices: vec![STRANGER] }], ..known() };
    assert_eq!(welcomed(&welcome(STRANGER, true), &accepted), Welcomed::Joined { accepted: true });
}

#[test]
fn a_home_on_the_sessions_machine_itself_has_no_letter_so_its_first_welcome_is_offered() {
    // Its letter is the machine itself, which can't add its own home.
    let on_the_machine = Welcome { letter: None, ..welcome(LETTER, false) };
    assert_eq!(welcomed(&on_the_machine, &Known::default()), Welcomed::Offered { the_machine: false });
    let in_one_before = Welcome { letter: None, ..welcome(SEEN, true) };
    assert_eq!(welcomed(&in_one_before, &known()), Welcomed::Joined { accepted: false }, "once in, as any home");
}
