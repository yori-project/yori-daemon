//! Who may use a session's chat (sharing and
//! security, "Rules for code"): only a key with a role in the session,
//! decided by its connection; only a device in the chat posts, and never
//! a proposal; a key package is given once, to a device in the chat, of a
//! device with a role.

use super::harness::{Link, Person, Room, Took, start_session};
use super::rogue::{leaf_of, naming_relay, rogue_chat};
use bytes::Bytes;
use mls_rs::MlsMessage;
use mls_rs::group::proposal::ProposalType;
use mls_rs::group::{ProposalSender, ReceivedMessage};
use mls_rs::mls_rules::{DefaultMlsRules, EncryptionOptions};
use yori_chat::{OwnCommit, RelayKey};
use yori_net::DeviceKey;
use yori_proto::{ChatPost, ChatRefusal, ChatStanding, ClientMsg, Role, ServerMsg};

/// Every chat request about `session`.
fn every_request(session: &str) -> Vec<Box<dyn FnOnce(u64) -> ClientMsg>> {
    let name = || session.to_string();
    let (a, b, c, d, e, f) = (name(), name(), name(), name(), name(), name());
    let (g, h) = (name(), name());
    vec![
        Box::new(move |id| ClientMsg::ChatWatch { id, session: a }),
        Box::new(move |id| ClientMsg::ChatOpen { id, session: b, public_state: Bytes::new() }),
        Box::new(move |id| ClientMsg::ChatPost { id, session: c, post: ChatPost::ToChat(Bytes::new()) }),
        Box::new(move |id| ClientMsg::ChatKeyPackages { id, session: d, packages: vec![] }),
        Box::new(move |id| ClientMsg::ChatKeyPackage { id, session: e, device: [7; 32] }),
        Box::new(move |id| ClientMsg::ChatTaken { id, session: f, chat: Bytes::from_static(b"a chat"), through: 1 }),
        Box::new(move |id| ClientMsg::ChatCannotFollow {
            id,
            session: g,
            chat: Bytes::from_static(b"a"),
            epoch: 1,
            why: yori_proto::CannotFollow::NoState,
        }),
        Box::new(move |id| ClientMsg::ChatDrop { id, session: h }),
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_with_no_role_in_the_session_is_refused_every_chat_request_no_session_as_a_value() {
    let mut room = Room::new().await;
    room.alice.say("not for mallory").await;
    start_session(&room.home, &mut room.alice.link, "web").await;
    // Mallory has a role on this machine, in another session.
    let mut mallory = Person::member(&room.d, "mallory", "web", Role::Editor).await;
    let id = yori_proto::id_address(room.d.session_id("api").unwrap());
    for session in ["api", id.as_str()] {
        for ask in every_request(session) {
            match mallory.link.ask(ask).await {
                (0, ServerMsg::ChatRefused { refusal, .. }) => assert_eq!(refusal, ChatRefusal::NoSession),
                other => panic!("mallory was answered: {other:?}"),
            }
        }
    }
    // Nothing of it changed the chat, and mallory's own session works.
    assert_eq!(room.alice.take().await, Took::Own);
    assert_eq!(mallory.watch().await.open(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_device_in_the_chat_posts_to_it_or_takes_a_key_package() {
    let mut room = Room::new().await;
    let mut ben = Person::member(&room.d, "ben", "api", Role::Editor).await;
    let status = ben.watch().await.open().cloned().unwrap();
    assert_eq!(status.you, ChatStanding::Outside { key_packages: 0 });
    let not_in_chat = Err(ChatRefusal::NotInChat { device: ben.device() });
    assert_eq!(ben.post(ChatPost::ToChat(Bytes::from_static(b"let me in"))).await, not_in_chat);
    let history = ChatPost::History { to: room.alice.device(), piece: Bytes::from_static(b"made up") };
    assert_eq!(ben.post(history).await, not_in_chat);
    let device = room.alice.device();
    let asked = ben.ask(|id, session| ClientMsg::ChatKeyPackage { id, session, device }).await;
    assert!(matches!(asked, ServerMsg::ChatRefused { refusal: ChatRefusal::OwnersOnly, .. }), "{asked:?}");
    // An owner's device outside the chat takes none either.
    let mut laptop = Person::paired(&room.d, &mut room.alice.link, "laptop", "api").await;
    laptop.watch().await;
    let asked = laptop.ask(|id, session| ClientMsg::ChatKeyPackage { id, session, device }).await;
    assert!(matches!(asked, ServerMsg::ChatRefused { refusal: ChatRefusal::NotInChat { .. }, .. }), "{asked:?}");
    // History is passed only to a device in the chat.
    let to_ben = ChatPost::History { to: ben.device(), piece: Bytes::from_static(b"too early") };
    assert_eq!(room.alice.post(to_ben).await, Err(ChatRefusal::NotInChat { device: ben.device() }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_proposal_a_member_makes_with_the_mls_library_itself_is_refused_and_the_chat_goes_on() {
    let mut room = Room::new().await;
    let mut ben = room.joined("ben", Role::Editor).await;
    let mut dee = Person::member(&room.d, "dee", "api", Role::Viewer).await;
    dee.watch().await;
    dee.give_key_packages(1).await;
    // Key packages are no secret: Ben holds a real one of Dee's, the one
    // the relay gives Alice.
    let package = room.alice.key_package_of(&dee.key()).await;
    let elsewhere = RelayKey::generate().unwrap().bind(&DeviceKey::generate().unwrap());

    // Ben's client, changed, proposes on his own chat state: to add Dee,
    // to remove Alice (an owner), to name another relay; and to add Dee
    // again, sealed so the relay can't read it.
    let mut rogue = rogue_chat(&ben, DefaultMlsRules::new());
    let alice_leaf = leaf_of(&rogue, &room.alice.key());
    let dees_package = || MlsMessage::from_bytes(&package).unwrap();
    let sealing = DefaultMlsRules::new().with_encryption_options(EncryptionOptions::new(true, Default::default()));
    let proposals = [
        (ProposalType::ADD, rogue.propose_add(dees_package(), vec![]).unwrap()),
        (ProposalType::REMOVE, rogue.propose_remove(alice_leaf, vec![]).unwrap()),
        (
            ProposalType::GROUP_CONTEXT_EXTENSIONS,
            rogue.propose_group_context_extensions(naming_relay(&elsewhere), vec![]).unwrap(),
        ),
        (ProposalType::ADD, rogue_chat(&ben, sealing).propose_add(dees_package(), vec![]).unwrap()),
    ];
    // Each is a proposal of this epoch, signed by Ben: Alice's client,
    // changed the same way, reads it as his.
    let mut reader = rogue_chat(&room.alice, DefaultMlsRules::new());
    let ben_leaf = leaf_of(&reader, &ben.key());
    for (kind, proposal) in &proposals {
        let read = reader.process_incoming_message(proposal.clone()).unwrap();
        assert!(
            matches!(&read, ReceivedMessage::Proposal(p)
                if p.sender == ProposalSender::Member(ben_leaf) && p.proposal.proposal_type() == *kind),
            "{read:?}"
        );
    }

    // The relay refuses each as a proposal, the sealed one as a change it
    // can't check, each as its own value (D27: a client never reads words),
    // and passes nothing on.
    let refusals = [ChatRefusal::ProposalPosted, ChatRefusal::ProposalPosted, ChatRefusal::ProposalPosted];
    let refusals = refusals.into_iter().chain([ChatRefusal::SealedChange]);
    for ((kind, proposal), refusal) in proposals.into_iter().zip(refusals) {
        let posted = ben.post(ChatPost::ToChat(proposal.to_bytes().unwrap().into())).await;
        assert_eq!(posted, Err(refusal), "{kind:?}");
    }
    assert_eq!(room.kept(), [] as [String; 0], "nothing is held for anyone");

    // The chat goes on: both still talk, and the next thing each takes is
    // what the other said; a commit is still ordered and taken.
    room.alice.say("still here").await;
    assert_eq!(ben.take().await, Took::Said("still here".into()));
    assert_eq!(room.alice.take().await, Took::Own);
    ben.say("so am i").await;
    assert_eq!(room.alice.take().await, Took::Said("so am i".into()));
    assert_eq!(ben.take().await, Took::Own);
    let add = room.alice.adding_with(&package, &dee.key());
    room.alice.post(add).await.expect("the add is ordered");
    assert!(matches!(room.alice.take().await, Took::Commit(_, OwnCommit::Applied)));
    let Took::Commit(commit, _) = ben.take().await else { panic!("no commit") };
    assert_eq!(*commit.added[0].device(), dee.key());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_package_is_given_once_one_to_each_device_in_the_chat_and_only_of_a_device_with_a_role() {
    let mut room = Room::new().await;
    let mut ben = Person::member(&room.d, "ben", "api", Role::Viewer).await;
    ben.watch().await;
    let too_many = ben.give_key_packages(9).await;
    assert!(
        matches!(too_many, ServerMsg::ChatRefused { refusal: ChatRefusal::TooBig { most: 8 }, .. }),
        "{too_many:?}"
    );
    assert!(matches!(ben.give_key_packages(2).await, ServerMsg::Done { .. }));

    // One to each device in the chat: nobody takes
    // them all, and a second ask is given hers again (an answer lost on its way
    // loses no key package).
    let of = |device| move |id, session| ClientMsg::ChatKeyPackage { id, session, device };
    let first = room.alice.ask(of(ben.device())).await;
    assert!(matches!(first, ServerMsg::ChatKeyPackage { .. }), "{first:?}");
    let again = room.alice.ask(of(ben.device())).await;
    let package = |answer: &ServerMsg| match answer {
        ServerMsg::ChatKeyPackage { package, .. } => Some(package.clone()),
        _ => None,
    };
    assert_eq!(package(&again), package(&first), "{again:?}");
    // A member in the chat takes none: only an owner's device adds.
    let mut cy = room.joined("cy", Role::Editor).await;
    let members = cy.ask(of(ben.device())).await;
    assert!(matches!(members, ServerMsg::ChatRefused { refusal: ChatRefusal::OwnersOnly, .. }), "{members:?}");
    // Another of the owner's devices, in the chat too, takes the other;
    // then none is left.
    let mut laptop = room.paired("laptop").await;
    assert!(matches!(laptop.ask(of(ben.device())).await, ServerMsg::ChatKeyPackage { .. }));
    let mut desk = room.paired("desk").await;
    let none = desk.ask(of(ben.device())).await;
    assert!(matches!(none, ServerMsg::ChatRefused { refusal: ChatRefusal::NoKeyPackage, .. }), "{none:?}");
    let nobodys = room.alice.ask(of([9; 32])).await;
    assert!(
        matches!(nobodys, ServerMsg::ChatRefused { refusal: ChatRefusal::NoRole { device }, .. } if device == [9; 32]),
        "{nobodys:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_with_no_chat_takes_nothing_until_one_is_opened_by_the_one_device_in_it() {
    let mut room = Room::unopened().await;
    room.alice.watch().await;
    let post = room.alice.post(ChatPost::ToChat(Bytes::from_static(b"early"))).await;
    assert_eq!(post, Err(ChatRefusal::NoChat));
    let given = room.alice.give_key_packages(1).await;
    assert!(matches!(given, ServerMsg::ChatRefused { refusal: ChatRefusal::NoChat, .. }), "{given:?}");

    // A chat that names another machine's relay isn't opened here.
    let other = Room::new().await;
    let foreign = other.alice.chat.as_ref().unwrap().public_state().unwrap();
    let open = |public_state: Vec<u8>| {
        move |id, session| ClientMsg::ChatOpen { id, session, public_state: public_state.into() }
    };
    let refused = room.alice.ask(open(foreign)).await;
    assert!(matches!(refused, ServerMsg::ChatRefused { refusal: ChatRefusal::Invalid { .. }, .. }), "{refused:?}");
    // The chat this device made is still its to open here.
    assert!(matches!(room.alice.open().await, ServerMsg::Done { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_from_before_chat_is_refused_in_words_and_never_sent_a_chat_message() {
    let mut room = Room::new().await;
    room.alice.say("held for alice").await;
    let mut older = Link::connect_speaking(&room.d, "alice", None, yori_proto::CHAT_SINCE - 1).await;
    for ask in every_request("api") {
        match older.ask(ask).await {
            (0, ServerMsg::Error { message, .. }) => assert!(message.starts_with("chat needs a client"), "{message}"),
            other => panic!("an older client was answered: {other:?}"),
        }
    }
    // Nothing was done for it: what is held is still held, untaken.
    assert_eq!(room.alice.take().await, Took::Own);
}
