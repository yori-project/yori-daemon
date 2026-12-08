//! Room on the machine, with small bounds: one
//! session filling the machine pushes out only its own chat's oldest
//! items, so its own away devices fall behind and another session's away
//! device stays in and is passed all it was held; a message the other
//! chats alone leave no room for, and a piece of history that doesn't
//! fit, are refused `MachineFull` with nothing changed, and the refused
//! session's watches are told `ChatAgain(Room)` once there is room, a
//! session's end that frees it among the ways.

use super::room::{Device, Machine, ROOMY, orders};
use crate::chat_relay::Bounds;
use bytes::Bytes;
use yori_proto::{ChatPost, ChatRefusal, ChatStanding};

/// The session that fills the machine, and another.
const FILLING: u64 = 1;
const OTHER: u64 = 2;

/// A floor below one message, and a bound a piece of history and a
/// message fit well within, so room comes back once the filling chat's
/// devices take what it holds.
const SMALL: Bounds = Bounds { chat_floor: 2 << 10, machine_bytes: 160 << 10, ..ROOMY };

/// A message of about 3 KiB.
fn words(n: usize) -> String {
    format!("{n:04}{}", "x".repeat(3 << 10))
}

/// A device that opened `session`'s chat, and one it let in.
fn pair(machine: &Machine, session: u64) -> (Device, Device) {
    let mut opener = Device::opening(machine, session);
    let mut other = Device::new(machine, false);
    opener.let_in(machine, session, &mut other);
    (opener, other)
}

#[test]
fn a_session_filling_the_machine_puts_its_own_away_devices_behind_and_no_other_sessions() {
    let machine = Machine::new(SMALL);
    let (mut ana, ben) = pair(&machine, OTHER);
    let held: Vec<u64> = (0..5).map(|n| ana.say(&machine, OTHER, &words(n))).collect();
    ana.take_all(&machine, OTHER);
    let (mut cy, dee) = pair(&machine, FILLING);
    // Past the machine's bound, from one session, Dee away: its messages
    // push out its own oldest, which Dee never took.
    let mut n = 0;
    while machine.standing(FILLING, &dee.key) == Some(ChatStanding::Inside) {
        assert!(n < 100, "never pushed out");
        cy.say(&machine, FILLING, &words(n));
        cy.take_all(&machine, FILLING);
        n += 1;
    }
    assert_eq!(machine.standing(FILLING, &dee.key), Some(ChatStanding::Behind), "its own away device");
    assert_eq!(machine.standing(OTHER, &ben.key), Some(ChatStanding::Inside), "another session's");
    let owed = orders(&machine.look(OTHER, &ben.key));
    assert!(held.iter().all(|order| owed.contains(order)), "{owed:?} lacks some of {held:?}");
}

#[test]
fn a_message_the_other_chats_leave_no_room_for_is_refused_with_nothing_changed() {
    let machine = Machine::new(Bounds { machine_bytes: 32 << 10, ..SMALL });
    let (mut ana, ben) = pair(&machine, OTHER);
    let before = ana.say(&machine, OTHER, "held for ben");
    // The filling chat holds more than the machine's bound: commits are
    // never refused for room, so its adds take it past.
    let mut cy = Device::opening(&machine, FILLING);
    while counted(&machine, FILLING) <= 32 << 10 {
        let add = cy.adding(&Device::new(&machine, false));
        cy.post(&machine, FILLING, add).unwrap();
        cy.take_all(&machine, FILLING);
    }
    let most = counted(&machine, FILLING) as u64;
    let sealed = ana.seal(&words(1));
    assert_eq!(ana.post(&machine, OTHER, ChatPost::ToChat(sealed)), Err(ChatRefusal::MachineFull { most }));
    assert!(orders(&machine.look(OTHER, &ben.key)).contains(&before), "it let go of its own for nothing");
}

#[test]
fn a_piece_of_history_that_doesnt_fit_lets_nothing_go_and_its_session_is_told_once_there_is_room() {
    let machine = Machine::new(SMALL);
    let (mut ana, ben) = pair(&machine, OTHER);
    let before = ana.say(&machine, OTHER, "held for ben");
    let (mut cy, dee) = pair(&machine, FILLING);
    // Short of the bound by less than the piece, nothing pushed out.
    let mut n = 0;
    while counted(&machine, FILLING) + (8 << 10) <= SMALL.machine_bytes {
        cy.say(&machine, FILLING, &words(n));
        n += 1;
    }
    let mut room = machine.relays.changes(OTHER);
    room.borrow_and_update();
    let piece = || ChatPost::History { to: ben.key, piece: Bytes::from(vec![7; 40 << 10]) };
    let refused = ana.post(&machine, OTHER, piece());
    assert!(matches!(refused, Err(ChatRefusal::MachineFull { .. })), "{refused:?}");
    assert!(orders(&machine.look(OTHER, &ben.key)).contains(&before), "a piece let something go");
    assert_eq!(room.borrow().room_again, 0, "told of room before there was any");
    // The filling chat's devices take what it holds: room again.
    cy.take_all(&machine, FILLING);
    let mut dee = dee;
    dee.take_all(&machine, FILLING);
    assert_eq!(counted(&machine, FILLING), 0);
    assert!(room.has_changed().unwrap() && room.borrow_and_update().room_again == 1, "not told of room");
    assert!(ana.post(&machine, OTHER, piece()).is_ok());
}

#[test]
fn a_session_whose_end_makes_room_has_the_refused_sessions_told() {
    let machine = Machine::new(SMALL);
    let (ana, ben) = pair(&machine, OTHER);
    let (mut cy, _dee) = pair(&machine, FILLING);
    let mut n = 0;
    while counted(&machine, FILLING) + (8 << 10) <= SMALL.machine_bytes {
        cy.say(&machine, FILLING, &words(n));
        n += 1;
    }
    let mut room = machine.relays.changes(OTHER);
    room.borrow_and_update();
    let piece = ChatPost::History { to: ben.key, piece: Bytes::from(vec![7; 40 << 10]) };
    assert!(matches!(ana.post(&machine, OTHER, piece), Err(ChatRefusal::MachineFull { .. })));
    // The filling session's last terminal ends: what its chat held goes.
    machine.session_ends(FILLING);
    assert!(room.has_changed().unwrap() && room.borrow_and_update().room_again == 1, "not told of room");
}

/// What `session`'s chat counts against the machine's bound.
fn counted(machine: &Machine, session: u64) -> usize {
    machine.relays.inner.lock().unwrap().chats[&session].counted()
}
