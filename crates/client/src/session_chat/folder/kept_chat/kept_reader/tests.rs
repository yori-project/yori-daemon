use super::KeptReader;
use crate::session_chat::folder::chat_folder::ChatFolder;
use crate::session_chat::folder::kept_chat::kept::{Kept, KeptAt, KeptHole, KeptMessage, keep};
use crate::session_chat::folder::sessions::session_files::SessionFiles;
use crate::session_chat::scratch::ScratchHome;

/// A chat this long, kept one step a message.
const LONG: u64 = 2_000;

fn message(counter: u64) -> Kept {
    let message = KeptMessage {
        sender: [2; 32],
        sent_at: counter,
        counter,
        text: format!("message {counter}"),
        terminal: None,
        signed: vec![0; 8],
    };
    Kept::Message { order: counter, at: counter, message }
}

#[test]
fn a_reader_of_a_long_chat_remembers_how_far_it_read_not_every_file_and_message() {
    let home = ScratchHome::new();
    let locked = ChatFolder::open(&home.0).unwrap().lock().unwrap();
    let files = SessionFiles::of(&[1; 32], "#1");
    let chat = [9u8; 16];
    for order in 1..=LONG {
        keep(&locked, &files, &chat, KeptAt::Item(order), &[message(order)]).unwrap();
    }
    let mut reader = KeptReader::default();
    let mut told = 0;
    loop {
        let (entries, more) = reader.read_next(&locked, &files, &|_| Ok(Some(LONG)), 64).unwrap();
        told += entries.len();
        if !more {
            break;
        }
    }
    assert_eq!(told, usize::try_from(LONG).unwrap(), "each entry once");
    assert!(reader.remembered() < 8, "it remembers {} things for a chat of {LONG}", reader.remembered());
}

#[test]
fn a_file_kept_after_one_of_a_later_order_is_read_once_and_so_is_a_history_written_late() {
    let home = ScratchHome::new();
    let locked = ChatFolder::open(&home.0).unwrap().lock().unwrap();
    let files = SessionFiles::of(&[1; 32], "#1");
    let chat = [9u8; 16];
    let mut reader = KeptReader::default();
    let mut read = |taken: u64| -> Vec<u64> {
        let (entries, more) = reader.read_next(&locked, &files, &|_| Ok(Some(taken)), usize::MAX).unwrap();
        assert!(!more);
        entries.iter().map(entry_counter).collect()
    };
    keep(&locked, &files, &chat, KeptAt::Item(3), &[message(3)]).unwrap();
    // This home's own message, ordered at 10 before it took 4 to 9.
    keep(&locked, &files, &chat, KeptAt::Item(10), &[message(10)]).unwrap();
    assert_eq!(read(3), [3, 10]);
    for order in 4..10 {
        keep(&locked, &files, &chat, KeptAt::Item(order), &[message(order)]).unwrap();
    }
    // The history of the join at 2, its gathering ended only now.
    let history = Kept::History { added_by: [5; 32], messages: vec![passed_on(1)], holes: vec![] };
    keep(&locked, &files, &chat, KeptAt::History(2), &[history]).unwrap();
    assert_eq!(read(10), [1, 4, 5, 6, 7, 8, 9]);
    assert_eq!(read(10), [] as [u64; 0], "nothing twice");
}

fn passed_on(counter: u64) -> KeptMessage {
    let Kept::Message { message, .. } = message(counter) else { unreachable!() };
    message
}

fn entry_counter(entry: &crate::session_chat::events::Entry) -> u64 {
    match &entry.what {
        crate::session_chat::events::Happened::Message { sent_at, .. } => *sent_at,
        other => panic!("{other:?}"),
    }
}

/// What `entry` is, as a test reads it: a message by its counter, or a line.
fn told(entry: &crate::session_chat::events::Entry) -> String {
    use crate::session_chat::events::Happened;
    match &entry.what {
        Happened::Message { sent_at, .. } => sent_at.to_string(),
        Happened::Restarted { .. } => "restarted".into(),
        Happened::LetInAgain { .. } => "again".into(),
        Happened::OlderChatsLetGo { count } => format!("{count} let go"),
        Happened::NotPassedOn { missing, .. } => format!("{missing} not passed on"),
        other => panic!("{other:?}"),
    }
}

/// A message `counter` the machine took at `at` by its clock.
fn message_at(counter: u64, at: u64) -> Kept {
    let Kept::Message { message, .. } = message(counter) else { unreachable!() };
    Kept::Message { order: counter, at, message }
}

#[test]
fn chats_are_read_in_this_homes_order_with_a_restart_and_a_rejoin_told_at_their_places_whatever_the_machines_times() {
    use crate::session_chat::folder::sessions::chats_record::{How, record_joined, record_opened};
    let home = ScratchHome::new();
    let locked = ChatFolder::open(&home.0).unwrap().lock().unwrap();
    let files = SessionFiles::of(&[1; 32], "#1");
    let (first, second) = ([9u8; 32], [8u8; 32]);
    record_opened(&locked, &files, &first, 0).unwrap();
    keep(&locked, &files, &first, KeptAt::Item(1), &[message_at(1, 1_000)]).unwrap();
    // The second chat, back-dated by its machine before the first.
    let by = How::Joined { by: [5; 32], machine_itself: false, accepted: false, order: 1 };
    record_joined(&locked, &files, (&second, 1), by).unwrap();
    for order in 2..=3 {
        keep(&locked, &files, &second, KeptAt::Item(order), &[message_at(order, 10)]).unwrap();
    }
    // Let into it again at order 3.
    let again = How::Joined { by: [5; 32], machine_itself: false, accepted: false, order: 3 };
    record_joined(&locked, &files, (&second, 4), again).unwrap();
    let mut reader = KeptReader::default();
    let (entries, more) = reader.read_next(&locked, &files, &|_| Ok(Some(3)), usize::MAX).unwrap();
    assert!(!more);
    assert_eq!(entries.iter().map(told).collect::<Vec<_>>(), ["1", "restarted", "2", "again", "3"]);
    // A welcome into an id this home had here, not past its last epoch,
    // or one it had under another session, is refused: nothing mixes.
    let reused = How::Joined { by: [6; 32], machine_itself: false, accepted: false, order: 9 };
    assert!(record_joined(&locked, &files, (&first, 0), reused).is_err(), "a reused id passed for the same chat");
    let elsewhere = SessionFiles::of(&[1; 32], "#2");
    assert!(record_joined(&locked, &elsewhere, (&second, 9), reused).is_err(), "a chat of another session");
}

#[test]
fn a_session_past_the_most_chats_starts_with_a_line_saying_how_many_older_ones_were_let_go() {
    use crate::session_chat::folder::sessions::chats_record::{MOST_CHATS, record_opened};
    let home = ScratchHome::new();
    let locked = ChatFolder::open(&home.0).unwrap().lock().unwrap();
    let files = SessionFiles::of(&[1; 32], "#1");
    let chats: Vec<[u8; 32]> = (0..=u8::try_from(MOST_CHATS).unwrap() + 1).map(|n| [n; 32]).collect();
    for chat in &chats {
        record_opened(&locked, &files, chat, 0).unwrap();
    }
    let last = chats.last().unwrap();
    keep(&locked, &files, last, KeptAt::Item(1), &[message_at(1, 1)]).unwrap();
    let mut reader = KeptReader::default();
    let (entries, _) = reader.read_next(&locked, &files, &|_| Ok(Some(1)), usize::MAX).unwrap();
    assert_eq!(entries.iter().map(told).collect::<Vec<_>>(), ["2 let go", "restarted", "1"]);
    assert_eq!(entries[0].placed, entries[1].placed, "placed as what it comes before");
    keep(&locked, &files, last, KeptAt::Item(2), &[message_at(2, 2)]).unwrap();
    let (entries, _) = reader.read_next(&locked, &files, &|_| Ok(Some(2)), usize::MAX).unwrap();
    assert_eq!(entries.iter().map(told).collect::<Vec<_>>(), ["2"], "told once");
}

#[test]
fn a_hole_in_a_history_is_told_after_the_message_before_it_or_after_them_all_when_that_was_kept_before() {
    let home = ScratchHome::new();
    let locked = ChatFolder::open(&home.0).unwrap().lock().unwrap();
    let files = SessionFiles::of(&[1; 32], "#1");
    let chat = [9u8; 16];
    let hole = |after, missing| KeptHole { sender: [2; 32], after, missing };
    // Passed 1, 2, 5 and 9; 7 was kept here before, so only the hole
    // after it has no message to follow.
    let messages = vec![passed_on(1), passed_on(2), passed_on(5), passed_on(9)];
    let history = Kept::History { added_by: [5; 32], messages, holes: vec![hole(2, 2), hole(5, 1), hole(7, 1)] };
    keep(&locked, &files, &chat, KeptAt::History(10), &[history]).unwrap();
    let mut reader = KeptReader::default();
    let (entries, _) = reader.read_next(&locked, &files, &|_| Ok(Some(10)), usize::MAX).unwrap();
    let told: Vec<String> = entries.iter().map(told).collect();
    assert_eq!(told, ["1", "2", "2 not passed on", "5", "1 not passed on", "9", "1 not passed on"]);
    assert!(entries.iter().all(|entry| entry.placed == crate::session_chat::events::Placed::PassedOn { by: [5; 32] }));
}
