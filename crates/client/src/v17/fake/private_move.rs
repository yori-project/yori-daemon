//! Moving a terminal to a private session, and an attachment taken private.

use super::*;

#[tokio::test]
async fn a_private_move_is_refused_here_by_a_daemon_of_26_and_asked_of_one_of_27() {
    // A daemon of 26 lists "shared", not "private-move".
    let mine: Vec<String> = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let older: Vec<String> = mine.iter().filter(|c| *c != "private-move").cloned().collect();
    let (core, mut d) = connected_saying(older).await;
    let refused = core.move_to_private("api/2").await;
    assert!(
        matches!(&refused, Err(Error::NotAnswered(why)) if why == "that machine's yori is older: it can't move a terminal to a private session (update it)"),
        "{refused:?}"
    );
    // The next thing it hears is the next request: nothing was sent for it.
    let listing = tokio::spawn({
        let core = core.clone();
        async move { core.invites().await }
    });
    let (_, msg) = d.next().await;
    let ClientMsg::Invites { id } = msg else { panic!("sent {msg:?} before it") };
    d.send(0, &ServerMsg::Invites { id, invites: Vec::new() }).await;
    listing.await.unwrap().unwrap();
    // One that can is asked; its answer is the new session, once listed.
    let (core, mut d) = connected_saying(mine).await;
    let moving = tokio::spawn({
        let core = core.clone();
        async move { core.move_to_private("api/2").await }
    });
    let (channel, msg) = d.next().await;
    let ClientMsg::MovePrivate { id, terminal } = msg else { panic!("{msg:?}") };
    assert_eq!((channel, terminal.as_str()), (0, "api/2"));
    let private = proto::SessionInfo {
        id: 8,
        name: "api-2".into(),
        members: Vec::new(),
        terminals: Vec::new(),
        structure: Default::default(),
        role: None,
        shared: false,
    };
    d.send(0, &ServerMsg::Event { seq: 1, change: proto::Change::SessionAdded(private) }).await;
    d.send(0, &ServerMsg::MovedPrivate { id, session: 8, terminal: "api-2/2".into() }).await;
    let session = moving.await.unwrap().unwrap();
    assert_eq!(session.as_str(), proto::id_address(8));
}

#[tokio::test]
async fn a_terminal_taken_private_ends_its_attachment_saying_who_took_it() {
    let (core, mut d) = connected().await;
    let mut opened = attached(&core, &mut d).await;
    let alice = proto::Person { name: "alice".into(), fingerprint: None, you: false };
    d.send(TERMINAL, &ServerMsg::TakenPrivate { by: alice }).await;
    d.send(TERMINAL, &ServerMsg::Closed).await;
    let events = events_until(&mut opened, |e| matches!(e, crate::Event::Detached(_))).await;
    let at =
        events.iter().position(|e| matches!(e, crate::Event::TakenPrivate { by } if by.name == "alice" && !by.is_you));
    let detached = events.iter().position(
        |e| matches!(e, crate::Event::Detached(Some(why)) if why == "alice moved api/1 to a private session"),
    );
    assert!(at.is_some() && at < detached, "{events:?}");
}
