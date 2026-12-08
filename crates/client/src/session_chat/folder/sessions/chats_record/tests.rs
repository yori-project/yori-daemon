use super::{ChatsRecord, How, MOST_CHATS, MOST_REJOINS, NotAReAdd, record_opened};
use crate::session_chat::folder::chat::chat_state::chat_folder;
use crate::session_chat::folder::chat_folder::ChatFolder;
use crate::session_chat::folder::sessions::session_files::SessionFiles;
use crate::session_chat::scratch::ScratchHome;

fn by(order: u64) -> How {
    How::Joined { by: [4; 32], machine_itself: false, accepted: false, order }
}

#[test]
fn a_rejoin_is_taken_only_past_the_last_epoch_held_and_numbered_at_its_place() {
    let mut record = ChatsRecord::default();
    record.joined(&[1; 32], 3, by(1)).unwrap();
    assert_eq!(record.joined(&[1; 32], 3, by(5)), Err(NotAReAdd { held: 3 }), "not past the epoch held");
    assert_eq!(record.joined(&[1; 32], 3, by(1)), Ok(vec![]), "the same welcome, taken again, changes nothing");
    record.opened(&[2; 32], 0);
    record.joined(&[1; 32], 4, by(9)).unwrap();
    let sequences: Vec<u64> = record.entry(&[1; 32]).unwrap().came_in.iter().map(|came| came.sequence).collect();
    assert_eq!(sequences, [1, 3], "after the chat opened between");
    assert_eq!(record.next_sequence(), 4);
}

#[test]
fn past_the_most_the_oldest_rejoin_and_the_oldest_chat_go() {
    let mut record = ChatsRecord::default();
    for epoch in 1..=u64::try_from(MOST_REJOINS).unwrap() + 2 {
        record.joined(&[1; 32], epoch, by(epoch)).unwrap();
    }
    let entry = record.entry(&[1; 32]).unwrap();
    assert_eq!((entry.came_in.len(), entry.rejoins_let_go), (MOST_REJOINS + 1, 1));
    assert_eq!(entry.came_in[0].how, by(1), "how it first had it stays");
    let mut let_go = Vec::new();
    for chat in 2..=u8::try_from(MOST_CHATS).unwrap() + 1 {
        let_go.extend(record.opened(&[chat; 32], 0));
    }
    assert_eq!(let_go, [vec![1; 32]], "the oldest chat, past the most");
    assert_eq!(record.entries().len(), MOST_CHATS);
    assert_eq!(record.chats_let_go(), 1, "counted");
    let_go.extend(record.opened(&[200; 32], 0));
    assert_eq!(record.chats_let_go(), 2);
}

#[test]
fn a_chat_let_go_past_the_most_goes_with_its_files() {
    let home = ScratchHome::new();
    let locked = ChatFolder::open(&home.0).unwrap().lock().unwrap();
    let files = SessionFiles::of(&[1; 32], "#1");
    let oldest = [0u8; 32];
    record_opened(&locked, &files, &oldest, 0).unwrap();
    locked.write(&chat_folder(&oldest).join("sent"), &[0; 8]).unwrap();
    for chat in 1..=u8::try_from(MOST_CHATS).unwrap() {
        record_opened(&locked, &files, &[chat; 32], 0).unwrap();
    }
    assert_eq!(locked.read(&chat_folder(&oldest).join("sent")).unwrap(), None, "its sent counter kept for good");
}
