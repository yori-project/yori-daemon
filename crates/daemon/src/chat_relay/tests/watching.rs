//! A daemon's chat watch, as a test reads it, and a chat whose end the
//! machine's disk can't record: the chat carries on
//! answering, live in memory and on disk, nothing refused for it; once
//! the disk records, the next tend ends it and tells its watches.

use super::carry_on::{Link, connect, open_as, start_session, started};
use crate::chat_relay::store;
use crate::worktrees::scratch::Scratch;
use bytes::Bytes;
use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;
use tokio::time::timeout;
use yori_chat::Text;
use yori_proto::{self as proto, ChatNow, ChatPost, ClientMsg, ServerMsg};

const WAIT: Duration = Duration::from_secs(10);

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_whose_end_the_disk_cant_record_answers_on_and_the_next_tend_once_it_can_ends_it_and_tells_its_watch() {
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: permissions don't stop root from writing in a folder");
        return;
    }
    let home = Scratch::new();
    let (d, logged) = started(&home).await;
    let session = start_session(&home, &d).await;
    let own = d.identity.device_key().unwrap();
    let device = *own.public().as_bytes();
    let mut chat = open_as(&d, session, &own);
    let mut link = connect(&d).await;
    let watching = watch(&mut link, 1).await;
    assert!(matches!(watching, (on, ServerMsg::ChatWatching { .. }) if on != 0), "{watching:?}");

    // The chat should end while `state/chat-relay/` is read-only.
    let sent = chat.send(Text::new("the last of it").unwrap()).unwrap();
    let post = ChatPost::ToChat(Bytes::from(sent.ciphertext));
    d.chat_relays.post(session, &device, post).unwrap().unwrap();
    let open =
        d.chat_relays.look(session, &device, 0).unwrap().expect("its session lives").status.open().cloned().unwrap();
    let (id, epoch) = (open.id, open.epoch);
    let relayed = store::dir(home.path());
    std::fs::set_permissions(&relayed, std::fs::Permissions::from_mode(0o500)).unwrap();
    d.chat_relays.cannot_follow(session, &device, &id, (epoch, proto::CannotFollow::NoState)).unwrap().unwrap();
    let still = d.chat_relays.look(session, &device, 0).unwrap().expect("its session lives").status;
    let logged_then = logged.lock().unwrap().join("\n");
    std::fs::set_permissions(&relayed, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(still.open().is_some_and(|open| open.id == id), "ended while its end couldn't be recorded: {still:?}");
    assert!(logged_then.contains("couldn't be recorded"), "{logged_then}");
    // The disk records again: the next tend ends it, and the watch is told.
    d.chat_relays.tend();
    let news = until(&mut link, |msg| matches!(msg, ServerMsg::ChatNews(status) if status.open().is_none())).await;
    assert!(matches!(news, ServerMsg::ChatNews(proto::ChatStatus { chat: ChatNow::None { .. } })), "{news:?}");
}

/// Ask to watch the session's chat as request `id`: the answer, and the
/// channel it came on.
pub(super) async fn watch(link: &mut Link, id: u64) -> (u16, ServerMsg) {
    let ask = ClientMsg::ChatWatch { id, session: "api".into() };
    proto::send_on(&mut link.1, 0, &ask).await.unwrap();
    loop {
        let (on, msg) = next(link).await;
        if msg.id() == Some(id) {
            return (on, msg);
        }
    }
}

/// The next message `is` picks out, those before it passed over.
pub(super) async fn until(link: &mut Link, is: impl Fn(&ServerMsg) -> bool) -> ServerMsg {
    loop {
        let (_, msg) = next(link).await;
        if is(&msg) {
            return msg;
        }
    }
}

async fn next(link: &mut Link) -> (u16, ServerMsg) {
    let got = timeout(WAIT, proto::recv_on::<_, ServerMsg>(&mut link.0)).await.expect("the daemon is quiet");
    got.unwrap().expect("the daemon hung up")
}
