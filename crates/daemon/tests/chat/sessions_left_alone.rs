//! A chat whose session this daemon doesn't hold but may be there still:
//! the sessions file is a later release's (a later release of its file
//! major wrote it, requiring a feature this one lacks), or keeps the
//! session for a later release's terminal. That daemon can't tell the
//! session ended, and lets go of none of its chats, as it starts, as it
//! carries on after a restart in place that failed, or as the session's
//! own last terminal is removed while it holds a later release's: the chat
//! waits for a newer build,
//! and the release that reads the file again finds each chat whole, what
//! is held for a device among it. And a damaged sessions file, whose
//! sessions ended as the daemon started: their chats with them.

use super::harness::{Link, Room, WAIT, daemon};
use super::person::{Person, Took};
use crate::support::eventually;
use crate::support::later_sessions::{
    KEPT_WHOLE, LATER_STARTER, file_of, later_sessions, needing_a_later_feature, until_ended_on_disk,
    with_a_later_terminal_kept_whole,
};
use std::path::Path;
use std::sync::Arc;
use yori_daemon::{Daemon, state};
use yori_proto::{self as proto, ChatNow, ChatRefusal, ClientMsg, Role, ServerMsg, WhyWaits};

#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_starting_on_a_later_releases_sessions_file_lets_go_of_no_chat() {
    let (room, ben) = held_for_ben().await;
    let readable = needing_a_later_feature(&room.home.0);

    let earlier = daemon(&room.home, "bbbbbbbbbbbb").await;
    assert_eq!(earlier.session_id("api"), None, "the session came back without its file");
    whole_again(&room, earlier, ben, readable).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_carrying_on_while_it_leaves_the_sessions_file_alone_lets_go_of_no_chat() {
    let (room, ben) = held_for_ben().await;
    let readable = needing_a_later_feature(&room.home.0);

    let earlier = daemon(&room.home, "bbbbbbbbbbbb").await;
    earlier.carry_on_after_failed_exec("a test's").await;
    whole_again(&room, earlier, ben, readable).await;
}

/// The session `api`, its chat open with ben in it and a message held for
/// him, no terminal of it running, and its daemon handed over: what is left
/// is in its files.
async fn held_for_ben() -> (Room, Person) {
    let mut room = Room::new().await;
    let mut ben = room.joined("ben", Role::Editor).await;
    ben.unwatch().await;
    room.alice.say("held for ben").await;
    assert_eq!(room.alice.take().await, Took::Own);
    let session = room.d.session_id("api").unwrap();
    let (_, killed) = room.alice.link.ask(|id| ClientMsg::Kill { id, terminal: "api".into() }).await;
    assert!(!matches!(killed, ServerMsg::Error { .. }), "{killed:?}");
    until_ended_on_disk(&room.home.0, session, WAIT).await;
    let successor = yori_daemon::version::info("bbbbbbbbbbbb");
    let (_, handed) = room.alice.link.ask(|id| ClientMsg::Handover { id, successor, force: false, check: false }).await;
    assert!(matches!(handed, ServerMsg::HandoverOk { .. }), "{handed:?}");
    (room, ben)
}

/// `earlier` is done with, and the later release runs again, reading the
/// sessions file as it was (`readable`): ben finds the same chat, and what
/// was held for him.
async fn whole_again(room: &Room, earlier: Arc<Daemon>, ben: Person, readable: Vec<u8>) {
    let chat = ben.chat_id();
    earlier.stop_writing();
    std::fs::write(state::sessions_file(&room.home.0), readable).unwrap();

    let later = daemon(&room.home, "cccccccccccc").await;
    let mut ben = ben.reconnected(&later, false).await;
    assert_eq!(ben.watch().await.open().map(|open| open.id.clone()), chat, "the chat is gone");
    assert_eq!(ben.take().await, Took::Said("held for ben".into()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_the_sessions_file_keeps_for_a_later_releases_terminal_keeps_its_chat_as_the_daemon_starts() {
    let (room, ben) = held_for_ben().await;
    let session = room.d.session_id("api").unwrap();
    std::fs::write(state::sessions_file(&room.home.0), later_sessions(session, "api", KEPT_WHOLE, false)).unwrap();

    let d = daemon(&room.home, "bbbbbbbbbbbb").await;
    assert_eq!(d.session_id("api"), None, "this release holds none of it");
    let mut ben = ben.reconnected(&d, false).await;
    assert!(waits_for_a_newer_build(&watch_by_id(&mut ben, session).await));
    // Woken, as every watch is when the daemon carries on after a restart
    // in place that failed, it is still not taken for ended.
    d.carry_on_after_failed_exec("a test's").await;
    assert!(waits_for_a_newer_build(&watch_by_id(&mut ben, session).await));
    assert!(chat_kept(&room.home.0, session), "its chat is gone");
}

/// The session's own last terminal removed, it leaves the list but is
/// still there, the later release's entry written on in it: its chat
/// waits, kept, and its history doesn't say it ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_holding_a_later_releases_terminal_keeps_its_chat_as_its_own_last_terminal_is_removed() {
    let mut room = Room::new().await;
    let ben = room.joined("ben", Role::Editor).await;
    let session = room.d.session_id("api").unwrap();
    let successor = yori_daemon::version::info("bbbbbbbbbbbb");
    let (_, handed) = room.alice.link.ask(|id| ClientMsg::Handover { id, successor, force: false, check: false }).await;
    assert!(matches!(handed, ServerMsg::HandoverOk { .. }), "{handed:?}");
    with_a_later_terminal_kept_whole(&room.home.0, session);

    let d = daemon(&room.home, "bbbbbbbbbbbb").await;
    assert_eq!(d.session_id("api"), Some(session), "its terminal came back in it");
    let mut alice = room.alice.reconnected(&d, true).await;
    removed(&mut alice, &d).await;
    let mut ben = ben.reconnected(&d, false).await;
    assert!(waits_for_a_newer_build(&watch_by_id(&mut ben, session).await));
    assert_eq!(ended_sessions(&mut alice).await, Vec::<u64>::new(), "its history says it ended");
    assert!(chat_kept(&room.home.0, session), "its chat is gone");
    let file = std::fs::read(state::sessions_file(&room.home.0)).unwrap();
    assert!(file.windows(LATER_STARTER.len()).any(|w| w == LATER_STARTER.as_bytes()), "its entry is gone");
}

/// Only who has a role in a session is told its chat waits: anyone else
/// is refused it as a session that isn't there, as for one that ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_may_be_there_is_no_session_to_someone_without_a_role_in_it() {
    let (room, ben) = held_for_ben().await;
    let session = room.d.session_id("api").unwrap();
    needing_a_later_feature(&room.home.0);

    let d = daemon(&room.home, "bbbbbbbbbbbb").await;
    let mut ben = ben.reconnected(&d, false).await;
    assert!(waits_for_a_newer_build(&watch_by_id(&mut ben, session).await));
    // Cy has a role in another session only.
    let cy = yori_net::DeviceKey::generate().unwrap();
    d.trust_member(&cy.public(), "cy", session + 1, Role::Editor).await.unwrap();
    let mut cy = Link::connect(&d, "cy", Some(d.admit(&cy.public()).unwrap())).await;
    let address = proto::id_address(session);
    let (_, refused) = cy.ask(|id| ClientMsg::ChatWatch { id, session: address }).await;
    assert!(matches!(refused, ServerMsg::ChatRefused { refusal: ChatRefusal::NoSession, .. }), "{refused:?}");
}

/// Only a chat kept is waited for: an owner, who has a role in any
/// session, asking by any id while the sessions file is left alone is
/// told there is no such session unless this machine keeps its chat, so
/// what the daemon keeps for waiting watches stays bounded by its disk.
#[tokio::test(flavor = "multi_thread")]
async fn while_the_sessions_file_is_left_alone_only_a_session_with_a_chat_kept_waits() {
    let (room, _ben) = held_for_ben().await;
    let session = room.d.session_id("api").unwrap();
    needing_a_later_feature(&room.home.0);

    let d = daemon(&room.home, "bbbbbbbbbbbb").await;
    let mut alice = room.alice.reconnected(&d, true).await;
    assert!(waits_for_a_newer_build(&watch_by_id(&mut alice, session).await));
    let refused = watch_by_id(&mut alice, session + 1).await;
    assert!(matches!(refused, ServerMsg::ChatRefused { refusal: ChatRefusal::NoSession, .. }), "{refused:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_sessions_file_ends_its_sessions_chats_as_the_daemon_starts() {
    let (room, ben) = held_for_ben().await;
    let session = room.d.session_id("api").unwrap();
    // A body that is no message at all: a key whose varint never ends.
    std::fs::write(state::sessions_file(&room.home.0), file_of(vec![0xff])).unwrap();

    let d = daemon(&room.home, "bbbbbbbbbbbb").await;
    assert!(!chat_kept(&room.home.0, session), "its chat is kept");
    let mut alice = room.alice.reconnected(&d, true).await;
    assert_eq!(ended_sessions(&mut alice).await, [session], "its history doesn't say it ended");
    let refused = watch_by_id(&mut alice, session).await;
    assert!(matches!(refused, ServerMsg::ChatRefused { refusal: ChatRefusal::NoSession, .. }), "{refused:?}");
    assert!(d.admit(&ben.key()).is_err(), "ben is still a member of it");
}

/// `alice` ends `api`'s one terminal and removes it: the session leaves
/// `d`'s list.
async fn removed(alice: &mut Person, d: &Arc<Daemon>) {
    let (_, killed) = alice.link.ask(|id| ClientMsg::Kill { id, terminal: "api".into() }).await;
    assert!(!matches!(killed, ServerMsg::Error { .. }), "{killed:?}");
    // Refused while its program still runs.
    let gone = eventually(WAIT, async || {
        let (_, answer) = alice.link.ask(|id| ClientMsg::Remove { id, terminal: "api".into() }).await;
        if matches!(answer, ServerMsg::Done { .. }) { Ok(()) } else { Err(answer) }
    });
    gone.await.unwrap_or_else(|answer| panic!("never removed: {answer:?}"));
    assert_eq!(d.session_id("api"), None, "the session is still listed");
}

/// What `person`'s daemon answers as they watch the chat of session
/// `session`, named by its id, as a client asks every watch after its
/// first.
async fn watch_by_id(person: &mut Person, session: u64) -> ServerMsg {
    person.session = proto::id_address(session);
    person.ask(|id, session| ClientMsg::ChatWatch { id, session }).await
}

/// `answer` is a watch whose chat waits for a newer build.
fn waits_for_a_newer_build(answer: &ServerMsg) -> bool {
    let ServerMsg::ChatWatching { status, .. } = answer else { return false };
    matches!(status.chat, ChatNow::Waits { why: WhyWaits::NewerBuild, .. })
}

/// Whether `home` keeps a chat of session `session`.
fn chat_kept(home: &Path, session: u64) -> bool {
    home.join("state/chat-relay").join(format!("{session:016x}")).is_dir()
}

/// The ids of the sessions whose history says they ended.
async fn ended_sessions(alice: &mut Person) -> Vec<u64> {
    match alice.link.ask(|id| ClientMsg::SessionsEnded { id }).await.1 {
        ServerMsg::SessionsEnded { sessions, .. } => sessions.into_iter().map(|s| s.id).collect(),
        other => panic!("expected SessionsEnded, got {other:?}"),
    }
}
