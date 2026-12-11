//! The files the daemon didn't read are told by itself only to an Owner
//! of the machine whose client listed `files-not-read-news`: first thing
//! after its welcome, the same lists `Status` says. An owner whose client
//! didn't ask, and a member whatever its client listed, are never told.

use super::{Grant, LetIn, One, Scratch, daemon_in};
use yori_proto::{ClientMsg, FileLeftAlone, FilesNotRead, LeftAlone, ServerMsg, capability};

const ASKING: [&str; 2] = [capability::SESSIONS, capability::FILES_NOT_READ_NEWS];

/// A home whose history file a later release wrote: left as it is.
fn with_a_later_history() -> Scratch {
    let home = Scratch::new();
    yori_daemon::state::make_dir(&home.0).unwrap();
    let histories = yori_daemon::history::dir(&home.0);
    std::fs::create_dir_all(&histories).unwrap();
    let later = [b"yorihist".as_slice(), &99u32.to_be_bytes(), b"a later release's"].concat();
    std::fs::write(histories.join(format!("{:016x}.log", 7)), &later).unwrap();
    home
}

#[tokio::test]
async fn an_owner_whose_client_asked_is_told_the_files_not_read_first_as_status_says_them() {
    let home = with_a_later_history();
    let daemon = daemon_in(&home).await;
    let mut kai = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &ASKING).await;
    let history = FileLeftAlone { kind: "history".into(), why: LeftAlone::NewerMajor(99) };
    let told = FilesNotRead { left_alone: vec![history], set_aside: Vec::new() };
    assert_eq!(kai.told().await, (0, ServerMsg::FilesNotRead(told.clone())), "first, on channel 0");
    let ServerMsg::Status { status, .. } = kai.ask(|id| ClientMsg::Status { id }).await else { panic!("status") };
    assert_eq!((status.left_alone, status.set_aside), (told.left_alone, told.set_aside));
}

#[tokio::test]
async fn an_owner_whose_client_didnt_ask_and_a_member_are_never_told_the_files_not_read() {
    let home = with_a_later_history();
    let daemon = daemon_in(&home).await;
    let owner = One::let_in(&daemon, LetIn::Granted(Grant::Machine), 1 << 20).await;
    let member = One::let_in_listing(&daemon, LetIn::Granted(Grant::sessions([])), 1 << 20, &ASKING).await;
    for (who, mut one) in [("an owner that didn't ask", owner), ("a member", member)] {
        // Told before anything asked is answered, if at all.
        let id = 1;
        one.send(0, &ClientMsg::Status { id }).await;
        loop {
            let (_, msg) = one.told().await;
            assert!(!matches!(msg, ServerMsg::FilesNotRead(_)), "{who} was told them");
            if msg.id() == Some(id) {
                break;
            }
        }
    }
}
