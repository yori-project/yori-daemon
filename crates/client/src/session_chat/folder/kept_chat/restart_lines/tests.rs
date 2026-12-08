use super::{LinesTold, due, restart_of};
use crate::session_chat::events::{Happened, Placed};
use crate::session_chat::folder::sessions::chats_record::{ChatsRecord, How};
use crate::session_chat::status::{LetInBy, Restart};

const PLACED: Placed = Placed::Ordered { order: 1, at: 1 };

/// A session whose first chat this home opened and whose second the
/// machine's own device let it into.
fn two_chats() -> ChatsRecord {
    let mut record = ChatsRecord::default();
    record.opened(&[1; 32], 0);
    record.joined(&[2; 32], 1, How::Joined { by: [7; 32], machine_itself: true, accepted: false, order: 1 }).unwrap();
    record
}

#[test]
fn the_status_says_a_restart_while_this_home_is_in_or_waits_for_a_chat_after_the_first() {
    let record = two_chats();
    assert_eq!(restart_of(&ChatsRecord::default(), None), None, "no chat had yet");
    assert_eq!(restart_of(&record, Some(&[1; 32])), None, "the first");
    assert_eq!(restart_of(&record, Some(&[2; 32])), Some(Restart::LetIn(LetInBy::TheMachine)));
    assert_eq!(restart_of(&record, Some(&[3; 32])), Some(Restart::Waiting), "a chat it isn't in yet");
    assert_eq!(restart_of(&record, None), Some(Restart::Waiting));
}

#[test]
fn a_restart_line_is_told_once_before_a_later_chat_and_never_before_the_first() {
    let record = two_chats();
    let mut told = LinesTold::default();
    assert!(due(&record, &[1; 32], &mut LinesTold::default(), (Some(1), PLACED)).is_empty());
    let lines = due(&record, &[2; 32], &mut told, (Some(2), PLACED));
    assert!(matches!(&lines[..], [line] if line.what == Happened::Restarted { let_in_by: LetInBy::TheMachine }));
    assert!(due(&record, &[2; 32], &mut told, (Some(3), PLACED)).is_empty(), "told once");
}
