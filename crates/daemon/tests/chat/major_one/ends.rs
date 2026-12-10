//! A chat's watch in major 1 ends as in legacy, saying why: the machine
//! given a new key, or a member's key removed from trust entirely, after
//! which `LetInNoMore` is the connection's last word. A chat whose files
//! can't be read waits, told as its status and as each refusal, and only
//! an owner's device drops it, once it is stuck.

use super::super::harness::{Link, Major, Room, daemon};
use bytes::Bytes;
use std::os::unix::fs::PermissionsExt as _;
use yori_daemon::version;
use yori_proto::{ChatEnd, ChatNow, ChatPost, ChatRefusal, ClientMsg, Role, ServerMsg, WhyWaits};

/// The machine's own user on its socket, in legacy: the trust store's
/// requests and the hand-over aren't said in major 1 yet.
async fn owner_in_legacy(room: &Room) -> Link {
    Link::connect(&room.d, "alice", None).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_watch_on_the_machines_socket_ends_when_the_machine_is_given_a_new_key_in_major_1() {
    let mut room = Room::new_in(Major::One).await;
    let (_, renewed) = owner_in_legacy(&room).await.ask(|id| ClientMsg::Key { id, new: true }).await;
    assert!(matches!(renewed, ServerMsg::Key { .. }), "{renewed:?}");
    loop {
        match room.alice.told().await {
            ServerMsg::ChatEnded(end) => break assert_eq!(end, ChatEnd::NewKey),
            ServerMsg::ChatNews(_) => {}
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_removed_from_trust_is_told_its_watch_ended_then_let_in_no_more_in_major_1() {
    let mut room = Room::new_in(Major::One).await;
    let mut ben = room.joined("ben", Role::Editor).await;
    let mut owner = owner_in_legacy(&room).await;
    let (_, removed) = owner.ask(|id| ClientMsg::Untrust { id, who: "ben".into(), session: None, check: false }).await;
    assert!(matches!(removed, ServerMsg::Untrusted { .. }), "{removed:?}");
    loop {
        match ben.told().await {
            ServerMsg::ChatEnded(end) => break assert_eq!(end, ChatEnd::NoRole),
            ServerMsg::ChatItem(_) | ServerMsg::ChatNews(_) => {}
            other => panic!("{other:?}"),
        }
    }
    let last = ben.link.told_on(0).await;
    assert!(matches!(last, ServerMsg::LetInNoMore { .. }), "{last:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_whose_files_cant_be_read_waits_and_only_an_owners_device_drops_it_in_major_1() {
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: permissions don't stop root from reading the chat's files");
        return;
    }
    let mut room = Room::new_in(Major::One).await;
    let ben = room.joined("ben", Role::Editor).await;
    room.alice.say("kept").await;
    let drop_chat = |id, session| ClientMsg::ChatDrop { id, session };
    let healthy = room.alice.ask(drop_chat).await;
    assert!(matches!(healthy, ServerMsg::ChatRefused { refusal: ChatRefusal::NotStuck, .. }), "{healthy:?}");

    // Handed over, and the next daemon can't read the chat's cold file.
    let successor = version::info("bbbbbbbbbbbb");
    let mut owner = owner_in_legacy(&room).await;
    let (_, handed) = owner.ask(|id| ClientMsg::Handover { id, successor, force: false, check: false }).await;
    assert!(matches!(handed, ServerMsg::HandoverOk { .. }), "{handed:?}");
    let session = room.d.session_id("api").unwrap();
    let folder = room.home.0.join("state/chat-relay").join(format!("{session:016x}"));
    let cold = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.file_name().unwrap().to_string_lossy().starts_with("cold-"))
        .expect("a cold file");
    std::fs::set_permissions(&cold, std::fs::Permissions::from_mode(0o000)).unwrap();
    let next = daemon(&room.home, "bbbbbbbbbbbb").await;

    let mut alice = room.alice.reconnected(&next, true).await;
    let watching = alice.ask(|id, session| ClientMsg::ChatWatch { id, session }).await;
    let ServerMsg::ChatWatching { status, .. } = watching else { panic!("{watching:?}") };
    assert!(matches!(status.chat, ChatNow::Waits { why: WhyWaits::Unreadable, .. }), "{status:?}");
    let posted = alice.post(ChatPost::ToChat(Bytes::from_static(b"meanwhile"))).await;
    assert_eq!(posted, Err(ChatRefusal::Waits { why: WhyWaits::Unreadable }));
    let mut ben = ben.reconnected(&next, false).await;
    let members = ben.ask(drop_chat).await;
    assert!(matches!(members, ServerMsg::ChatRefused { refusal: ChatRefusal::OwnersOnly, .. }), "{members:?}");
    assert!(matches!(alice.ask(drop_chat).await, ServerMsg::Done { .. }), "an owner's device drops it");
}
