//! A session's chat while its machine's daemon can't tell whether the
//! session is there: a later release wrote the sessions file (a newer file
//! major), so the daemon that runs leaves it alone and holds none of its
//! sessions. A member's home asks for the chat, watches it and posts to
//! it, and is told the chat waits for a later release, never that the session
//! is gone: it lets go of nothing. Once a daemon reads the file again, the
//! chat carries on where it was.

use super::{Chatting, files_under, member, session_of};
use crate::support::{Machine, WAIT, eventually, holds, within};
use std::path::Path;
use yori_client::chat::{Refusal, WhyWaits};
use yori_client::session_chat::{ChatEvent, NotSent, Standing};
use yori_client::{Role, SessionId};

#[tokio::test]
async fn a_chat_whose_sessions_file_a_later_release_wrote_waits_lets_nothing_go_and_carries_on_once_it_is_read() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let started = session_of(&bob).await;
    let session = started.session;
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    let (kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Editor).await;
    studio.keep_port();
    let mut kais = Chatting::open(&kai, &session);
    kais.until_up_to_date_inside().await;
    bobs.say("before").await;
    kais.until_said("before").await;
    // No terminal of it runs: the sessions file alone brings it back.
    within("ending", bob.end(&started.terminal)).await.expect("ended");
    until_ended_on_disk(&studio.home, &session).await;
    drop((bobs, bob));
    studio.kill_daemon();
    let readable = of_a_later_file_major(&studio.home);

    let _earlier = studio.connect("bob").await;
    let waits = |c: &Chatting| matches!(c.standing(), Some(Standing::MachineWaits { why: WhyWaits::NewerBuild, .. }));
    kais.until("its watch told the chat waits for a later release", waits).await;
    let mut asked_again = Chatting::open(&kai, &session);
    asked_again.until("the chat asked for again waits for a later release", waits).await;
    let posted = within("posting", kais.chat.send("while it waits")).await;
    assert!(matches!(posted, Ok(Err(NotSent::Refused(Refusal::Waits(WhyWaits::NewerBuild))))), "{posted:?}");
    for chat in [&kais, &asked_again] {
        assert!(!chat.seen.iter().any(|event| matches!(event, ChatEvent::Ended(_))), "{:?}", chat.seen);
    }
    assert_eq!(gone_marks(&kai_home.home), Vec::<std::path::PathBuf>::new(), "kai's home let the chat go");
    drop(asked_again);

    studio.kill_daemon();
    std::fs::write(yori_daemon::state::sessions_file(&studio.home), readable).unwrap();
    let _later = studio.connect("bob").await;
    kais.until_up_to_date_inside().await;
    kais.say("after").await;
    assert!(kais.texts().contains(&"before".to_string()), "{:?}", kais.texts());
}

/// Make `home`'s sessions file one of the next file major, as a later
/// release writes it: the file as it was is given back, to put back when
/// that later release runs.
fn of_a_later_file_major(home: &Path) -> Vec<u8> {
    let path = yori_daemon::state::sessions_file(home);
    let readable = std::fs::read(&path).unwrap();
    let (header, body) = readable.split_first_chunk::<4>().expect("a header");
    let later = u32::from_be_bytes(*header) + 1;
    std::fs::write(&path, [later.to_be_bytes().as_slice(), body].concat()).unwrap();
    readable
}

/// Wait until `home`'s sessions file says every terminal of `session`
/// ended, so a daemon that starts brings none of them back running.
async fn until_ended_on_disk(home: &Path, session: &SessionId) {
    let id = yori_proto::parse_id(session.as_str()).expect("a session's id");
    let ended = eventually(WAIT, async || {
        let file = yori_daemon::state::load_sessions(home).unwrap().value().expect("the sessions file is read");
        let terminals: Vec<_> = file.sessions.into_iter().filter(|s| s.id == id).flat_map(|s| s.terminals).collect();
        holds(!terminals.is_empty() && terminals.iter().all(|t| t.ended.is_some()))
    })
    .await;
    assert!(ended.is_ok(), "the session's terminal never ended on disk");
}

/// Every mark in `home`'s chat folder saying a session's chat is gone.
fn gone_marks(home: &Path) -> Vec<std::path::PathBuf> {
    files_under(&home.join("chat")).into_iter().filter(|file| file.ends_with("gone")).collect()
}
