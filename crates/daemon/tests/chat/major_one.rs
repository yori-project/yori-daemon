//! Chat in protocol major 1, served by the one loop legacy is served by:
//! the machine's own user, another device of its owner and members of
//! every role chat through it beside a member who speaks legacy, each told
//! the others' roles; a key with no role in the session is refused every
//! chat request, a member can't open the chat or take a key package and
//! one outside it can't post, as in legacy, nor give more key packages
//! than a device may; a member whose role is taken away is told their
//! watch ended. How watches end, and a stuck chat, are `ends`; a call
//! from a member's terminal, `in_a_terminal`.

mod ends;
mod in_a_terminal;

use super::authority::every_request;
use super::harness::{Major, Person, Room, Took, start_session};
use bytes::Bytes;
use yori_proto::{ChatEnd, ChatPost, ChatRefusal, ClientMsg, Role, ServerMsg};

/// Each of `people` takes what `by` said, `by` its own back.
async fn everyone_takes(people: &mut [&mut Person], by: &str, said: &str) {
    for person in people {
        let took = person.take().await;
        let expected = if person.name == by { Took::Own } else { Took::Said(said.into()) };
        assert_eq!(took, expected, "{}", person.name);
    }
}

/// Each of `people` takes the commit that added someone.
async fn everyone_takes_a_commit(people: &mut [&mut Person]) {
    for person in people {
        let took = person.take().await;
        assert!(matches!(took, Took::Commit(..)), "{}: {took:?}", person.name);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn owners_devices_and_members_of_every_role_chat_in_major_1_beside_one_in_legacy() {
    let mut room = Room::new_in(Major::One).await;
    let mut ben = room.joined("ben", Role::Editor).await;
    room.alice.say("hello ben").await;
    assert_eq!(ben.take().await, Took::Said("hello ben".into()));

    let mut dee = room.joined("dee", Role::Viewer).await;
    everyone_takes_a_commit(&mut [&mut ben]).await;
    assert_eq!(dee.heard(), ["hello ben"], "the newcomer has the chat's history");
    let mut laptop = room.paired("laptop").await;
    everyone_takes_a_commit(&mut [&mut ben, &mut dee]).await;
    let mut cy = room.joined_in("cy", Role::Editor, Major::Legacy).await;
    everyone_takes_a_commit(&mut [&mut ben, &mut dee, &mut laptop]).await;

    dee.say("from a viewer").await;
    let mut everyone = [&mut room.alice, &mut ben, &mut dee, &mut laptop, &mut cy];
    everyone_takes(&mut everyone, "dee", "from a viewer").await;
    everyone[4].say("from legacy").await;
    everyone_takes(&mut everyone, "cy", "from legacy").await;
    for person in everyone {
        assert_eq!(person.heard(), ["hello ben", "from a viewer", "from legacy"], "{}", person.name);
    }

    // The machine names each device's role in the session.
    room.alice.unwatch().await;
    let chat = room.alice.watch().await.open().cloned().unwrap();
    let owner = |p: &Person| (p.device(), Role::Owner);
    let expected = [owner(&room.alice), (ben.device(), Role::Editor), (dee.device(), Role::Viewer), owner(&laptop)];
    let expected = expected.into_iter().chain([(cy.device(), Role::Editor)]);
    let mut roles = chat.roles.clone();
    let mut expected: Vec<_> = expected.collect();
    roles.sort();
    expected.sort();
    assert_eq!(roles, expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_with_no_role_in_the_session_is_refused_every_chat_request_in_major_1() {
    let mut room = Room::new_in(Major::One).await;
    start_session(&room.home, &mut room.alice.link, "web").await;
    // Mallory has a role on this machine, in another session.
    let mut mallory = Person::member_in(&room.d, "mallory", "web", Role::Editor, Major::One).await;
    let id = yori_proto::id_address(room.d.session_id("api").unwrap());
    for session in ["api", id.as_str()] {
        for ask in every_request(session) {
            match mallory.link.ask(ask).await {
                (0, ServerMsg::ChatRefused { refusal, .. }) => assert_eq!(refusal, ChatRefusal::NoSession),
                other => panic!("mallory was answered: {other:?}"),
            }
        }
    }
    assert_eq!(mallory.watch().await.open(), None, "her own session's chat");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_opens_no_chat_takes_no_key_package_and_posts_only_inside_in_major_1() {
    let mut room = Room::unopened_in(Major::One).await;
    let mut cy = Person::member_in(&room.d, "cy", "api", Role::Editor, Major::One).await;
    room.alice.watch().await;
    cy.watch().await;
    let members = cy.open().await;
    assert!(matches!(members, ServerMsg::ChatRefused { refusal: ChatRefusal::OwnersOnly, .. }), "{members:?}");
    assert!(matches!(room.alice.open().await, ServerMsg::Done { .. }), "the owner's device opens it");

    let mut ben = Person::member_in(&room.d, "ben", "api", Role::Viewer, Major::One).await;
    ben.watch().await;
    assert!(matches!(ben.give_key_packages(2).await, ServerMsg::Done { .. }));
    let device = ben.device();
    let asked = cy.ask(|id, session| ClientMsg::ChatKeyPackage { id, session, device }).await;
    assert!(matches!(asked, ServerMsg::ChatRefused { refusal: ChatRefusal::OwnersOnly, .. }), "{asked:?}");
    let taken = room.alice.ask(|id, session| ClientMsg::ChatKeyPackage { id, session, device }).await;
    assert!(matches!(taken, ServerMsg::ChatKeyPackage { .. }), "{taken:?}");

    let posted = ben.post(ChatPost::ToChat(Bytes::from_static(b"let me in"))).await;
    assert_eq!(posted, Err(ChatRefusal::NotInChat { device }));

    // More key packages than a device may give: refused before they are
    // read, as a value naming the most.
    let packages = vec![Bytes::from_static(b"p"); yori_proto::chat::MAX_KEY_PACKAGES + 1];
    let too_many = ben.ask(|id, session| ClientMsg::ChatKeyPackages { id, session, packages }).await;
    let most = u32::try_from(yori_proto::chat::MAX_KEY_PACKAGES).unwrap();
    assert!(
        matches!(too_many, ServerMsg::ChatRefused { refusal: ChatRefusal::TooBig { most: m }, .. } if m == most),
        "{too_many:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_who_loses_their_role_is_told_their_watch_ended_in_major_1() {
    let mut room = Room::new_in(Major::One).await;
    let mut ben = room.joined("ben", Role::Editor).await;
    room.untrust("ben", "api").await;
    loop {
        match ben.told().await {
            ServerMsg::ChatEnded(end) => break assert_eq!(end, ChatEnd::NoRole),
            ServerMsg::ChatItem(_) | ServerMsg::ChatNews(_) => {}
            other => panic!("{other:?}"),
        }
    }
}
