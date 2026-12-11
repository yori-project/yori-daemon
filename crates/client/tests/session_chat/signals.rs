//! The session's machine's typed signals,
//! against a daemon the test plays: a request refused `Restarting` is
//! told as the machine away and asked again once it says it carries on,
//! a message sent across it ordered once; a watch is asked again by the
//! session's id (from the first when the caller named it so), and its
//! refusal there (`NoSession`), or a request's,
//! gives the chat up as the session's end does; refused by the name the caller gave, nothing
//! is given up; and a session missing from the machine's listing of this
//! home's sessions, which is no typed signal, gives nothing up.

use super::ended::{Played, SESSION, WATCH, asked};
use yori_client::chat::{End, Refusal};
use yori_client::fake::{proto, reconnect};
use yori_client::session_chat::{Backlog, ChatEvent, Entry, Happened};
use yori_client::{Error, SessionId};

#[tokio::test]
async fn a_send_refused_restarting_is_told_away_and_ordered_once_when_the_machine_says_it_carries_on() {
    let (played, client, mut d) = Played::start().await;
    let mut chat = played.watch(&client, &mut d, 1).await;
    played.opened(&mut d).await;
    while !matches!(chat.next().await, Some(ChatEvent::UpToDate)) {}
    let refuse = async {
        let (0, proto::ClientMsg::ChatPost { id, post, .. }) = asked(&mut d).await else { panic!("not posted") };
        d.send(0, &proto::ServerMsg::ChatRefused { id, refusal: proto::ChatRefusal::Restarting }).await;
        post
    };
    let (sent, refused) = tokio::join!(chat.send("across the handover"), refuse);
    assert!(matches!(sent, Err(Error::Disconnected)), "{sent:?}");
    // The handover failed: posted again, the same bytes, and kept once.
    d.send(WATCH, &proto::ServerMsg::ChatAgain(proto::Again::Unsealed)).await;
    let (0, proto::ClientMsg::ChatPost { id, post, .. }) = asked(&mut d).await else { panic!("not posted again") };
    assert_eq!(post, refused, "sealed anew");
    d.send(0, &proto::ServerMsg::ChatPosted { id, order: 1, at: 1 }).await;
    let mut seen = Vec::new();
    let kept_once = async {
        while let Some(event) = chat.next().await {
            let said = matches!(&event, ChatEvent::Kept(Entry { what: Happened::Message { text, .. }, .. }) if text == "across the handover");
            seen.push(event);
            if said {
                return;
            }
        }
    };
    tokio::time::timeout(crate::support::WAIT, kept_once).await.expect("never kept");
    assert!(seen.contains(&ChatEvent::Away), "never told away: {seen:?}");
}

#[tokio::test]
async fn a_watch_is_asked_again_by_the_sessions_id_and_refused_there_gives_the_chat_up_as_the_sessions_end() {
    let (played, client, mut d) = Played::start().await;
    let mut chat = client.chat(&SessionId::new("api"), Backlog::Nothing).unwrap();
    let (0, proto::ClientMsg::ChatWatch { id, session }) = asked(&mut d).await else { panic!("no watch") };
    assert_eq!(session, "api", "first asked as the caller named it");
    let status = played.status(None, 1);
    d.send(WATCH, &proto::ServerMsg::ChatWatching { id, status, session: SESSION, held: 0 }).await;
    played.opened(&mut d).await;
    while !matches!(chat.next().await, Some(ChatEvent::UpToDate)) {}
    // The connection ends: asked again on the next by the session's id.
    let mut d = reconnect(&client, proto::PROTOCOL_VERSION, 2, vec![]).await.unwrap();
    let (0, proto::ClientMsg::ChatWatch { id, session }) = asked(&mut d).await else { panic!("not watched again") };
    assert_eq!(session, proto::id_address(SESSION), "asked again by the caller's spelling");
    d.send(0, &proto::ServerMsg::ChatRefused { id, refusal: proto::ChatRefusal::NoSession }).await;
    let ended = async {
        loop {
            match chat.next().await {
                Some(ChatEvent::Ended(end)) => return end,
                Some(_) => {}
                None => panic!("ended without saying"),
            }
        }
    };
    let end = tokio::time::timeout(crate::support::WAIT, ended).await.expect("never ended");
    assert_eq!(end, End::NoSession);
    let session = played.session_folder();
    assert!(session.join("gone").exists() && !session.join("chat").exists(), "not given up");
}

#[tokio::test]
async fn a_watch_first_asked_by_the_sessions_id_and_refused_there_gives_the_chat_up_as_the_sessions_end() {
    let (played, client, mut d) = Played::start().await;
    let mut chat = played.watch(&client, &mut d, 1).await;
    played.opened(&mut d).await;
    while !matches!(chat.next().await, Some(ChatEvent::UpToDate)) {}
    drop(chat);
    // The session ended while this home was away: its next client asks
    // for the chat by the session's id.
    let mut chat = client.chat(&SessionId::new(proto::id_address(SESSION)), Backlog::Nothing).unwrap();
    let id = loop {
        match asked(&mut d).await {
            (0, proto::ClientMsg::ChatWatch { id, .. }) => break id,
            (_, proto::ClientMsg::Close) => {}
            other => panic!("not watched again: {other:?}"),
        }
    };
    d.send(0, &proto::ServerMsg::ChatRefused { id, refusal: proto::ChatRefusal::NoSession }).await;
    let ended = async {
        loop {
            match chat.next().await {
                Some(ChatEvent::Ended(end)) => return end,
                Some(_) => {}
                None => panic!("ended without saying"),
            }
        }
    };
    let end = tokio::time::timeout(crate::support::WAIT, ended).await.expect("never ended");
    assert_eq!(end, End::NoSession);
    let session = played.session_folder();
    assert!(session.join("gone").exists() && !session.join("chat").exists(), "not given up");
}

#[tokio::test]
async fn a_watch_refused_no_session_by_the_name_the_caller_gave_ends_saying_so_and_gives_nothing_up() {
    let (played, client, mut d) = Played::start().await;
    let mut chat = client.chat(&SessionId::new("nope"), Backlog::Nothing).unwrap();
    let (0, proto::ClientMsg::ChatWatch { id, .. }) = asked(&mut d).await else { panic!("no watch") };
    d.send(0, &proto::ServerMsg::ChatRefused { id, refusal: proto::ChatRefusal::NoSession }).await;
    let ended = async {
        loop {
            match chat.next().await {
                Some(ChatEvent::Ended(end)) => return end,
                Some(_) => {}
                None => panic!("ended without saying"),
            }
        }
    };
    let end = tokio::time::timeout(crate::support::WAIT, ended).await.expect("never ended");
    assert_eq!(end, End::Refused(Refusal::NoSession));
    let gone = super::files_under(&played.home.join("chat/machines")).into_iter().filter(|file| file.ends_with("gone"));
    assert_eq!(gone.count(), 0, "a session was marked ended");
}

#[tokio::test]
async fn a_request_refused_no_session_as_the_sessions_last_terminal_exits_gives_the_chat_up_as_the_sessions_end() {
    let (played, client, mut d) = Played::start().await;
    let mut chat = played.watch(&client, &mut d, 1).await;
    played.opened(&mut d).await;
    while !matches!(chat.next().await, Some(ChatEvent::UpToDate)) {}
    // The chat started over; the open of the next is in flight as the
    // session's last terminal exits. Requests name the session by its
    // id, so the refusal means that session.
    d.send(WATCH, &proto::ServerMsg::ChatNews(played.status(None, 2))).await;
    let (0, proto::ClientMsg::ChatOpen { id, session, .. }) = asked(&mut d).await else { panic!("not opened") };
    assert_eq!(session, proto::id_address(SESSION));
    d.send(0, &proto::ServerMsg::ChatRefused { id, refusal: proto::ChatRefusal::NoSession }).await;
    let ended = async {
        loop {
            match chat.next().await {
                Some(ChatEvent::Ended(end)) => return end,
                Some(_) => {}
                None => panic!("ended without saying"),
            }
        }
    };
    let end = tokio::time::timeout(crate::support::WAIT, ended).await.expect("never ended");
    assert_eq!(end, End::NoSession);
    let session = played.session_folder();
    assert!(session.join("gone").exists() && !session.join("chat").exists(), "not given up");
}

#[tokio::test]
async fn a_session_missing_from_the_listing_as_another_sessions_chat_looks_keeps_its_chat() {
    let (played, client, mut d) = Played::start().await;
    // This home opens the chat of a second session, just let into it.
    let mut second = client.chat(&SessionId::new(proto::id_address(2)), Backlog::Nothing).unwrap();
    let (0, proto::ClientMsg::ChatWatch { id, .. }) = asked(&mut d).await else { panic!("no watch") };
    let status = played.status(None, 9);
    d.send(WATCH, &proto::ServerMsg::ChatWatching { id, status, session: 2, held: 0 }).await;
    let (0, proto::ClientMsg::ChatOpen { id, .. }) = asked(&mut d).await else { panic!("not opened") };
    d.send(0, &proto::ServerMsg::Done { id }).await;
    let folder = played.folder_of(2);
    let held = std::fs::read(folder.join("chat")).expect("its chat");
    d.send(WATCH, &proto::ServerMsg::ChatNews(played.status(Some(held.clone()), 0))).await;
    while !matches!(second.next().await, Some(ChatEvent::UpToDate)) {}
    drop(second);

    // The machine's listing of this home's sessions doesn't have it yet
    // as the first session's chat looks.
    let mut d = reconnect(&client, proto::PROTOCOL_VERSION, 2, vec![listed(SESSION)]).await.unwrap();
    let _first = played.watch(&client, &mut d, 1).await;
    let (0, proto::ClientMsg::ChatOpen { .. }) = asked(&mut d).await else { panic!("not opened") };
    assert_eq!(std::fs::read(folder.join("chat")).ok(), Some(held), "its chat was given up");
    assert!(!folder.join("gone").exists(), "it was marked ended");
}

/// The session `id` as a listing names it.
fn listed(id: u64) -> proto::SessionInfo {
    proto::SessionInfo {
        id,
        name: format!("session-{id}"),
        members: Vec::new(),
        terminals: Vec::new(),
        structure: Default::default(),
        role: Some(proto::Role::Owner),
        shared: false,
    }
}
