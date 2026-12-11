//! A chat a later release wrote is a file the daemon didn't read: told by
//! itself to an Owner of the machine whose client asked for the files not
//! read, at once as it connects, and told again once the chat is gone
//! with its session.

use super::harness::{Link, Major, Room, WAIT, daemon};
use crate::support::eventually;
use crate::support::hand_over::{hand_over, successor};
use std::path::Path;
use yori_proto::{ClientMsg, FileLeftAlone, FilesNotRead, LeftAlone, ServerMsg, capability};

/// The file major a later release wrote the chat's hot file in.
const LATER_MAJOR: u32 = 3;

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_a_later_release_wrote_is_told_to_an_owner_who_asked_and_told_gone_with_its_session() {
    let room = Room::new_in(Major::One).await;
    let session = room.d.session_id("api").unwrap();
    let handed = hand_over(&room.d, successor("bbbbbbbbbbbb"), false).await;
    assert!(matches!(handed, ServerMsg::HandoverOk { .. }), "{handed:?}");
    written_by_a_later_release(&room.home.0, session);

    let d = daemon(&room.home, "bbbbbbbbbbbb").await;
    let asked = [capability::SESSIONS, capability::FILES_NOT_READ_NEWS];
    let mut owner = Link::connect_listing(&d, "alice", None, Major::One, &asked).await;
    let later = FileLeftAlone { kind: "chat-relay-hot".into(), why: LeftAlone::NewerMajor(LATER_MAJOR) };
    let at_first = FilesNotRead { left_alone: vec![later], set_aside: Vec::new() };
    assert_eq!(owner.told_on(0).await, ServerMsg::FilesNotRead(at_first), "told first, before the latest release");

    ended(&mut owner).await;
    let none = FilesNotRead { left_alone: Vec::new(), set_aside: Vec::new() };
    assert_eq!(next_files_not_read(&mut owner).await, none, "the chat went with its session");
}

/// `api`'s one terminal ended and removed, as `owner` asks: the session
/// ends.
async fn ended(owner: &mut Link) {
    let (_, killed) = owner.ask(|id| ClientMsg::Kill { id, terminal: "api".into() }).await;
    assert!(!matches!(killed, ServerMsg::Error { .. }), "{killed:?}");
    // Refused while its program still runs.
    let gone = eventually(WAIT, async || {
        let (_, answer) = owner.ask(|id| ClientMsg::Remove { id, terminal: "api".into() }).await;
        if matches!(answer, ServerMsg::Done { .. }) { Ok(()) } else { Err(answer) }
    });
    gone.await.unwrap_or_else(|answer| panic!("never removed: {answer:?}"));
}

/// The chat of `session` in `home` as a later release of its file major
/// wrote it: its hot file's header says that major.
fn written_by_a_later_release(home: &Path, session: u64) {
    let hot = home.join("state/chat-relay").join(format!("{session:016x}")).join("hot");
    let mut bytes = std::fs::read(&hot).unwrap();
    bytes[8..12].copy_from_slice(&LATER_MAJOR.to_be_bytes());
    std::fs::write(&hot, bytes).unwrap();
}

/// The next files not read `link` is told, what else it is told on
/// channel 0 passed over.
async fn next_files_not_read(link: &mut Link) -> FilesNotRead {
    loop {
        if let ServerMsg::FilesNotRead(files) = link.told_on(0).await {
            return files;
        }
    }
}
