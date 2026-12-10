//! What the session's machine holds and keeps: a
//! device that was away is passed what it missed, in order, and again
//! until it says it took it; a watch is sent only a window at a time;
//! what is held survives a restart and goes with the session; and nothing
//! the machine keeps holds a message in the clear or a chat key, nor does
//! the session history say anything of chat.

use super::harness::{Link, Person, Room, Took, daemon};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use yori_daemon::version;
use yori_proto::{ChatEnd, ChatRefusal, ClientMsg, HistoryEntry, Role, ServerMsg};

#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_was_away_is_passed_what_it_missed_in_order_until_it_says_it_took_it() {
    let mut room = Room::new().await;
    let mut ben = room.joined("ben", Role::Editor).await;
    ben.unwatch().await;
    let said = [room.alice.say("one").await, room.alice.say("two").await, room.alice.say("three").await];

    // Back, he is passed all three; read but not said taken, they come
    // again on his next watch.
    ben.watch().await;
    let orders = [ben.item().await.order, ben.item().await.order, ben.item().await.order];
    assert_eq!(orders, said);
    ben.unwatch().await;
    ben.watch().await;
    for words in ["one", "two", "three"] {
        assert_eq!(ben.take().await, Took::Said(words.into()));
    }
    // Taken, they are his; the machine holds them for him no longer.
    for _ in said {
        assert_eq!(room.alice.take().await, Took::Own);
    }
    assert_eq!(room.kept(), [] as [String; 0]);
    assert_eq!(ben.unwatch().await, []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_watch_is_sent_64_items_past_what_its_device_took_and_more_as_it_takes_them() {
    let mut room = Room::new().await;
    let mut ben = room.joined("ben", Role::Editor).await;
    ben.unwatch().await;
    let mut said = Vec::new();
    for n in 0..66 {
        said.push(room.alice.say(&format!("message {n}")).await);
    }
    ben.watch().await;
    let mut passed = Vec::new();
    for _ in 0..64 {
        passed.push(ben.item().await.order);
    }
    assert_eq!(passed, said[..64]);
    // Nothing more was sent: the rest waits until he takes some.
    assert_eq!(ben.unwatch().await, []);
    ben.watch().await;
    for _ in 0..66 {
        assert!(matches!(ben.take().await, Took::Said(_)));
    }
    assert_eq!(ben.taken, said[65]);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_held_is_passed_by_the_next_daemon_after_a_restart() {
    let mut room = Room::new().await;
    let mut ben = room.joined("ben", Role::Editor).await;
    ben.unwatch().await;
    let relay_before = ben.watch().await.relay().cloned();
    ben.unwatch().await;
    room.alice.say("before the restart").await;
    assert_eq!(room.alice.take().await, Took::Own);
    let successor = version::info("bbbbbbbbbbbb");
    let (_, handed) = room.alice.link.ask(|id| ClientMsg::Handover { id, successor, force: false, check: false }).await;
    assert!(matches!(handed, ServerMsg::HandoverOk { .. }), "{handed:?}");
    // Once it handed over it relays nothing: the files are the next daemon's.
    let late = room.alice.chat.as_mut().unwrap().send(yori_chat::Text::new("too late").unwrap()).unwrap();
    let session = "api".to_string();
    let post = yori_proto::ChatPost::ToChat(late.ciphertext.into());
    let (_, refused) = room.alice.link.ask(|id| ClientMsg::ChatPost { id, session, post }).await;
    assert!(
        matches!(&refused, ServerMsg::ChatRefused { refusal: yori_proto::ChatRefusal::Restarting, .. }),
        "{refused:?}"
    );

    let next = daemon(&room.home, "bbbbbbbbbbbb").await;
    let mut ben = ben.reconnected(&next, false).await;
    assert_eq!(
        ben.watch().await.relay().cloned(),
        relay_before,
        "the relay key is the home's: the same machine to the chat"
    );
    assert_eq!(ben.take().await, Took::Said("before the restart".into()));
    let mut alice = room.alice.reconnected(&next, true).await;
    alice.watch().await;
    ben.say("after it").await;
    // Her own "too late" was never passed on, so it is not what comes next.
    assert_eq!(alice.take().await, Took::Said("after it".into()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_lives_on_after_a_crash_while_its_sessions_holder_is_slow_to_answer() {
    let mut room = Room::new().await;
    let ben = room.joined("ben", Role::Editor).await;
    let chat = ben.chat_id();
    // A crash: nothing saved for the next daemon but the state files.
    let successor = version::info("bbbbbbbbbbbb");
    let (_, handed) = room.alice.link.ask(|id| ClientMsg::Handover { id, successor, force: false, check: false }).await;
    assert!(matches!(handed, ServerMsg::HandoverOk { .. }), "{handed:?}");
    std::fs::remove_file(yori_daemon::state::restart_file(&room.home.0)).unwrap();
    // Its holder keeps running, but hangs up on the next daemon: the
    // session lists no terminal while it waits for it.
    let _silent = SilentHolder::in_place_of(&room.home.0);

    let next = daemon(&room.home, "bbbbbbbbbbbb").await;
    let mut alice = room.alice.reconnected(&next, true).await;
    let (_, status) = alice.link.ask(|id| ClientMsg::Status { id }).await;
    assert!(matches!(&status, ServerMsg::Status { status, .. } if status.terminals.is_empty()), "{status:?}");
    // Its chat is still the session's, for its members and its owner.
    let mut ben = ben.reconnected(&next, false).await;
    assert_eq!(ben.watch().await.open().map(|open| open.id.clone()), chat);
    alice.watch().await;
    alice.say("while its holder is quiet").await;
    assert_eq!(ben.take().await, Took::Said("while its holder is quiet".into()));
}

/// A holder's socket that hangs up on whoever connects, in place of the
/// one an in-process daemon started in `home` (whose holder keeps
/// running, moved aside): the next daemon finds a holder that isn't
/// answering yet.
struct SilentHolder(tokio::task::JoinHandle<()>);

impl SilentHolder {
    fn in_place_of(home: &Path) -> SilentHolder {
        let sockets = std::fs::read_dir(home.join("holders")).unwrap().map(|entry| entry.unwrap().path());
        let socket =
            sockets.into_iter().find(|p| p.extension().is_some_and(|x| x == "sock")).expect("a holder's socket");
        std::fs::rename(&socket, home.join("real.sock")).unwrap();
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        SilentHolder(tokio::spawn(async move {
            while let Ok((hung_up, _)) = listener.accept().await {
                drop(hung_up);
            }
        }))
    }
}

impl Drop for SilentHolder {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sessions_chat_goes_with_the_session_and_its_watch_says_so() {
    let mut room = Room::new().await;
    room.alice.say("held when the session ends").await;
    let folder = room.home.0.join("state/chat-relay");
    // Its chat, and nothing beside it.
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);

    let (_, killed) = room.alice.link.ask(|id| ClientMsg::Kill { id, terminal: "api/1".into() }).await;
    assert!(matches!(killed, ServerMsg::Done { .. }), "{killed:?}");
    crate::support::eventually(super::harness::WAIT, async || {
        let (_, removed) = room.alice.link.ask(|id| ClientMsg::Remove { id, terminal: "api/1".into() }).await;
        crate::support::holds(matches!(removed, ServerMsg::Done { .. }))
    })
    .await
    .expect("the terminal ended and was removed");
    loop {
        match room.alice.told().await {
            ServerMsg::ChatEnded(end) => break assert_eq!(end, ChatEnd::SessionEnded),
            ServerMsg::ChatItem(_) => {}
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "deleted before its watch was told");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_whose_only_role_was_in_the_session_is_told_its_chat_ended_before_the_connection_closes() {
    let mut room = Room::new().await;
    // Watching, not in the chat yet: nothing of the chat changes for him.
    let mut ben = Person::member(&room.d, "ben", "api", Role::Editor).await;
    ben.watch().await;
    let (_, killed) = room.alice.link.ask(|id| ClientMsg::Kill { id, terminal: "api/1".into() }).await;
    assert!(matches!(killed, ServerMsg::Done { .. }), "{killed:?}");
    crate::support::eventually(super::harness::WAIT, async || {
        let (_, removed) = room.alice.link.ask(|id| ClientMsg::Remove { id, terminal: "api/1".into() }).await;
        crate::support::holds(matches!(removed, ServerMsg::Done { .. }))
    })
    .await
    .expect("the terminal ended and was removed");
    // His key loses its last role with the session, and his connection
    // closes: his watch said why first (were it closed first, reading
    // would find the daemon hung up).
    loop {
        match ben.told().await {
            ServerMsg::ChatEnded(end) => break assert_eq!(end, ChatEnd::SessionEnded),
            ServerMsg::ChatItem(_) | ServerMsg::ChatNews(_) => {}
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_watch_on_the_machines_socket_ends_when_the_machine_is_given_a_new_key() {
    let mut room = Room::new().await;
    let before = room.alice.device();
    let (_, renewed) = room.alice.link.ask(|id| ClientMsg::Key { id, new: true }).await;
    assert!(matches!(renewed, ServerMsg::Key { .. }), "{renewed:?}");
    // It watched as the old key's device, which the machine no longer is.
    loop {
        match room.alice.told().await {
            ServerMsg::ChatEnded(end) => break assert_eq!(end, ChatEnd::NewKey),
            ServerMsg::ChatNews(_) => {}
            other => panic!("{other:?}"),
        }
    }
    // The chat that named the old key's relay is gone, and the relay is
    // the new key's: watching again, a chat is opened afresh.
    room.alice.unwatch().await;
    let status = room.alice.watch().await;
    assert_eq!(status.open(), None);
    assert_ne!(status.relay().expect("a relay")[..32], before);
}

/// Every file under `dir`.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        match entry.file_type().unwrap() {
            kind if kind.is_dir() => files.extend(files_under(&entry.path())),
            kind if kind.is_file() => files.push(entry.path()),
            _ => {}
        }
    }
    files
}

fn holds(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|window| window == needle)
}

async fn history_of(link: &mut Link) -> Vec<HistoryEntry> {
    let ask = |id| ClientMsg::SessionHistory { id, session: "api".into(), before: None, limit: 500 };
    match link.ask(ask).await.1 {
        ServerMsg::SessionHistory { entries, .. } => entries,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_the_machine_keeps_holds_a_message_in_the_clear_or_a_chat_key_and_the_history_says_nothing_of_chat() {
    const SECRET_WORDS: &str = "the launch code is 7421-ZEBRA";
    let mut room = Room::unopened().await;
    let before = history_of(&mut room.alice.link).await;
    room.alice.watch().await;
    room.alice.open().await;
    // Ben is away while Alice writes: the machine holds it for him, the
    // welcome and the history that carries her earlier words too.
    room.alice.say(SECRET_WORDS).await;
    let mut ben = room.joined("ben", Role::Viewer).await;
    ben.unwatch().await;
    room.alice.say(&format!("again: {SECRET_WORDS}")).await;
    ben.say(&format!("ben repeats: {SECRET_WORDS}")).await;

    let relay = room.home.0.join("state/chat-relay");
    let held = files_under(&relay);
    assert!(held.len() >= 3, "items are held, and the chat's state: {held:?}");
    for file in &held {
        assert_eq!(std::fs::metadata(file).unwrap().permissions().mode() & 0o777, 0o600, "{file:?}");
        let folder = file.parent().unwrap();
        assert_eq!(std::fs::metadata(folder).unwrap().permissions().mode() & 0o777, 0o700, "{folder:?}");
    }
    let key_file = room.home.0.join("chat-relay.key");
    assert_eq!(std::fs::metadata(&key_file).unwrap().permissions().mode() & 0o777, 0o600);
    // The daemon opens no `chat/`: a home's own chat keys are its clients'.
    assert!(!room.home.0.join("chat").exists());
    let secrets = [room.alice.chat_secret.expose(), ben.chat_secret.expose()];
    for file in files_under(&room.home.0) {
        let bytes = std::fs::read(&file).unwrap();
        assert!(!holds(&bytes, SECRET_WORDS.as_bytes()), "{file:?} holds a message in the clear");
        // Its letters no hex can hold: a terminal's token, kept in hex,
        // holds any run of digits by chance.
        assert!(!holds(&bytes, b"ZEBRA"), "{file:?} holds part of a message in the clear");
        for secret in secrets {
            assert!(!holds(&bytes, secret), "{file:?} holds a chat key");
        }
    }
    // Opening the chat, key packages, an add, messages and history
    // passed on: the session history has none of it, as it records
    // nothing said.
    assert_eq!(history_of(&mut room.alice.link).await, before);
}

/// A change whose write failed is refused `NotKept` and didn't happen:
/// the chat is as it was, the same chat, so a watch sends nothing again
/// of what it sent before.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_not_kept_leaves_the_same_chat_to_a_watch_which_sends_nothing_again() {
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: permissions don't stop root from writing the chat's folder");
        return;
    }
    let mut room = Room::new().await;
    let mut ben = room.joined("ben", Role::Editor).await;
    room.alice.say("before").await;
    let before = ben.item().await;

    // A write fails: the change is refused, and the chat is as it was.
    let session = room.d.session_id("api").unwrap();
    let folder = room.home.0.join("state/chat-relay").join(format!("{session:016x}"));
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    let lost = room.alice.chat.as_mut().unwrap().send(yori_chat::Text::new("lost").unwrap()).unwrap();
    let post = yori_proto::ChatPost::ToChat(lost.ciphertext.into());
    let (_, failed) = room.alice.link.ask(|id| ClientMsg::ChatPost { id, session: "api".into(), post }).await;
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(&failed, ServerMsg::ChatRefused { refusal: ChatRefusal::NotKept, .. }), "{failed:?}");

    room.alice.say("after").await;
    let next = ben.item().await;
    assert!(next.order > before.order, "sent again: {next:?}");
}
