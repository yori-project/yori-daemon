//! The chat messages' frames, as the docs promise them.

use super::*;
use crate::{CAPABILITIES, CHAT_SINCE, ClientMsg, PROTOCOL_VERSION, ServerMsg, daemon_version, decode_on, encode_on};

const DEVICE: ChatDevice = [7; 32];

fn bytes(of: &'static [u8]) -> Bytes {
    Bytes::from_static(of)
}

fn every_post() -> [ChatPost; 3] {
    [
        ChatPost::ToChat(bytes(b"m")),
        ChatPost::Add { commit: bytes(b"c"), welcome: bytes(b"w") },
        ChatPost::History { to: DEVICE, piece: bytes(b"h") },
    ]
}

fn status(you: ChatStanding) -> ChatStatus {
    let chat = ChatInfo {
        id: bytes(b"i"),
        epoch: 2,
        devices: vec![DEVICE],
        waiting: vec![],
        held_back: vec![],
        you,
        roles: vec![(DEVICE, crate::Role::Editor)],
        unread: 3,
    };
    ChatStatus { chat: ChatNow::Open { relay: bytes(b"r"), info: chat } }
}

fn every_refusal() -> Vec<ChatRefusal> {
    vec![
        ChatRefusal::NoChat,
        ChatRefusal::AlreadyOpen,
        ChatRefusal::NotInChat { device: DEVICE },
        ChatRefusal::StaleEpoch { epoch: 4 },
        ChatRefusal::NoRole { device: DEVICE },
        ChatRefusal::WelcomeMissing,
        ChatRefusal::NothingAdded,
        ChatRefusal::OutsideLifetime,
        ChatRefusal::NoKeyPackage,
        ChatRefusal::HeldBack { remaining: 5 },
        ChatRefusal::CommitUnknown,
        ChatRefusal::TooBig { most: 8192 },
        ChatRefusal::NotThisHome,
        ChatRefusal::Invalid { why: "no".into() },
        ChatRefusal::NotYoursToRemove { device: DEVICE },
        ChatRefusal::HoldingTooMuch { most: 8192 },
        ChatRefusal::OwnersOnly,
        ChatRefusal::ProposalPosted,
        ChatRefusal::SealedChange,
        ChatRefusal::TooManyWaiting { most: 64 },
        ChatRefusal::NotNext,
        ChatRefusal::NotKept,
        ChatRefusal::Waits { why: WhyWaits::Roles },
        ChatRefusal::NotStuck,
        ChatRefusal::NoSession,
        ChatRefusal::Restarting,
        ChatRefusal::CommitFirst { epoch: 4 },
        ChatRefusal::MachineFull { most: 8192 },
        ChatRefusal::EmptyCommit,
    ]
}

/// One of every chat request, each way it can be asked.
pub(crate) fn every_request() -> Vec<ClientMsg> {
    let session = || "s".to_string();
    let mut all = vec![
        ClientMsg::ChatWatch { id: 1, session: session() },
        ClientMsg::ChatOpen { id: 2, session: session(), public_state: bytes(b"p") },
        ClientMsg::ChatKeyPackages { id: 6, session: session(), packages: vec![bytes(b"k")] },
        ClientMsg::ChatKeyPackage { id: 7, session: session(), device: DEVICE },
        ClientMsg::ChatTaken { id: 8, session: session(), chat: bytes(b"c"), through: 9 },
        ClientMsg::ChatCannotFollow {
            id: 10,
            session: session(),
            chat: bytes(b"c"),
            epoch: 9,
            why: CannotFollow::Commit,
        },
        ClientMsg::ChatCannotFollow {
            id: 10,
            session: session(),
            chat: bytes(b"c"),
            epoch: 9,
            why: CannotFollow::Welcome,
        },
        ClientMsg::ChatDrop { id: 11, session: session() },
        ClientMsg::ChatRead { id: 12, session: session(), chat: bytes(b"c"), through: 9 },
    ];
    all.extend(every_post().into_iter().map(|post| ClientMsg::ChatPost { id: 3, session: session(), post }));
    all
}

/// One of every chat answer and of what a watch tells, each way, on
/// the channel it comes on.
pub(crate) fn every_answer() -> Vec<(u16, ServerMsg)> {
    let item = |what| ServerMsg::ChatItem(ChatItem { order: 5, at: 6, what });
    let mut all = vec![
        (
            4,
            ServerMsg::ChatWatching {
                id: 1,
                status: ChatStatus { chat: ChatNow::None { relay: bytes(b"r"), next: [5; 16] } },
                session: 9,
                held: 0,
            },
        ),
        (4, item(ChatPassed::ToChat(bytes(b"m")))),
        (4, item(ChatPassed::Welcome(bytes(b"w")))),
        (4, item(ChatPassed::History(bytes(b"h")))),
        (4, ServerMsg::ChatNews(status(ChatStanding::Outside { key_packages: 3 }))),
        (4, ServerMsg::ChatNews(status(ChatStanding::Inside))),
        (4, ServerMsg::ChatNews(status(ChatStanding::Behind))),
        (4, ServerMsg::ChatNews(status(ChatStanding::Joining { epoch: 7 }))),
        (4, ServerMsg::ChatNews(ChatStatus { chat: ChatNow::Waits { why: WhyWaits::Unreadable, waited: 0 } })),
        (4, ServerMsg::ChatNews(ChatStatus { chat: ChatNow::Waits { why: WhyWaits::NewerBuild, waited: 3 } })),
        (4, ServerMsg::ChatNews(ChatStatus { chat: ChatNow::Waits { why: WhyWaits::RelayKeys, waited: 3 } })),
        (4, ServerMsg::ChatEnded(ChatEnd::NoRole)),
        (4, ServerMsg::ChatEnded(ChatEnd::SessionEnded)),
        (4, ServerMsg::ChatEnded(ChatEnd::NewKey)),
        (4, ServerMsg::ChatAgain(Again::Kept)),
        (4, ServerMsg::ChatAgain(Again::Unsealed)),
        (4, ServerMsg::ChatAgain(Again::Room)),
        (0, ServerMsg::ChatPosted { id: 3, order: 5, at: 6 }),
        (0, ServerMsg::ChatKeyPackage { id: 7, package: bytes(b"k") }),
    ];
    all.extend(every_refusal().into_iter().map(|refusal| (0, ServerMsg::ChatRefused { id: 3, refusal })));
    all
}

/// `frame` is `msg` on its channel, both ways.
fn is_frame<M>(channel: u16, msg: &M, frame: &[u8])
where
    M: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    assert_eq!(encode_on(channel, msg).unwrap(), frame, "{msg:?}");
    let (on, read) = decode_on::<M>(frame).unwrap();
    assert_eq!((on, &read), (channel, msg), "{msg:?}");
}

#[test]
fn the_chat_requests_come_after_every_other_as_these_bytes() {
    // After `Relay` (74): `ChatWatch` (75) to
    // `ChatCannotFollow` (81), then `ChatDrop` (82) and `ChatRead` (83),
    // each on channel 0 with its id and the session "s".
    let device = [7u8; 32];
    let frames: Vec<Vec<u8>> = vec![
        vec![0, 75, 1, 1, b's'],
        vec![0, 76, 2, 1, b's', 1, b'p'],
        vec![0, 78, 6, 1, b's', 1, 1, b'k'],
        [&[0, 79, 7, 1, b's'][..], &device].concat(),
        vec![0, 80, 8, 1, b's', 1, b'c', 9],
        // The epoch, then why: a commit (0), a welcome (3).
        vec![0, 81, 10, 1, b's', 1, b'c', 9, 0],
        vec![0, 81, 10, 1, b's', 1, b'c', 9, 3],
        vec![0, 82, 11, 1, b's'],
        vec![0, 83, 12, 1, b's', 1, b'c', 9],
        // `ChatPost` (77): to the chat (0), an add (1) with its
        // welcome, a piece of history (2) for a device.
        vec![0, 77, 3, 1, b's', 0, 1, b'm'],
        vec![0, 77, 3, 1, b's', 1, 1, b'c', 1, b'w'],
        [&[0, 77, 3, 1, b's', 2][..], &device, &[1, b'h']].concat(),
    ];
    let requests = every_request();
    assert_eq!(requests.len(), frames.len());
    for (ask, frame) in requests.iter().zip(&frames) {
        assert!(ask.is_request() && ask.id().is_some(), "{ask:?}");
        is_frame(0, ask, frame);
    }
}

#[test]
fn the_chat_answers_come_after_every_other_and_only_for_a_peer_of_their_version_as_these_bytes() {
    // After `HomeRelay` (76): `ChatWatching` (77), `ChatItem`
    // (78), `ChatNews` (79) and `ChatEnded` (80) on the watch's
    // channel, `ChatPosted` (81), `ChatKeyPackage` (82) and
    // `ChatRefused` (83) on channel 0; after `LetInNoMore` (84),
    // `ChatAgain` (85) on the watch's channel.
    let device = [7u8; 32];
    // The chat open (0), its relay "r": "i" in epoch 2 with one device,
    // nobody waiting and nobody held back; where the asking device stands
    // follows, then the one device's role (an editor, 1) and 3 unread.
    let chat = [&[0, 1, b'r', 1, b'i', 2, 1][..], &device, &[0, 0]].concat();
    let roles = [&[1][..], &device, &[1, 3]].concat();
    let mut frames: Vec<Vec<u8>> = vec![
        // No chat (1), the relay "r" and the next, its 16 bytes as they
        // are; the session's id, 9, after the status, and nothing held.
        [&[4, 77, 1, 1, 1, b'r'][..], &[5; 16], &[9, 0]].concat(),
        vec![4, 78, 5, 6, 0, 1, b'm'],
        vec![4, 78, 5, 6, 1, 1, b'w'],
        vec![4, 78, 5, 6, 2, 1, b'h'],
        [&[4, 79][..], &chat, &[0, 3], &roles].concat(),
        [&[4, 79][..], &chat, &[1], &roles].concat(),
        [&[4, 79][..], &chat, &[2], &roles].concat(),
        // Joining (3), in epoch 7.
        [&[4, 79][..], &chat, &[3, 7], &roles].concat(),
        // The chat waits (2), naming no relay: its files can't be read
        // (0), a newer yori kept it (1), the relay keys can't be loaded
        // (3); then for how many milliseconds.
        vec![4, 79, 2, 0, 0],
        vec![4, 79, 2, 1, 3],
        vec![4, 79, 2, 3, 3],
        vec![4, 80, 0],
        vec![4, 80, 1],
        vec![4, 80, 2],
        // Ask again: a write was kept (0), a handover failed (1), there is
        // room (2).
        vec![4, 85, 0],
        vec![4, 85, 1],
        vec![4, 85, 2],
        vec![0, 81, 3, 5, 6],
        vec![0, 82, 7, 1, b'k'],
    ];
    // Each refusal by its number, with what it carries.
    let carried: [&[u8]; 29] = [
        &[],
        &[],
        &device,
        &[4],
        &device,
        &[],
        &[],
        &[],
        &[],
        // Held back 5 ms more; an unknown commit.
        &[5],
        &[],
        &[0x80, 0x40],
        &[],
        &[2, b'n', b'o'],
        &device,
        &[0x80, 0x40],
        &[],
        &[],
        &[],
        // 64, as a varint.
        &[64],
        &[],
        &[],
        // Who has a role can't be read (2).
        &[2],
        &[],
        &[],
        &[],
        // Commit first, of epoch 4; the machine full at 8192 bytes, as a
        // varint; an empty commit.
        &[4],
        &[0x80, 0x40],
        &[],
    ];
    for (number, more) in (0u8..).zip(carried) {
        frames.push([&[0, 83, 3, number][..], more].concat());
    }
    let answers = every_answer();
    assert_eq!(answers.len(), frames.len());
    for ((channel, answer), frame) in answers.iter().zip(&frames) {
        assert_eq!(answer.since(), CHAT_SINCE, "{answer:?}");
        is_frame(*channel, answer, frame);
    }
}

#[test]
fn a_daemon_that_relays_chat_says_so_and_one_that_doesnt_is_read_as_the_version_before() {
    assert_eq!(CAPABILITIES.last(), Some(&"chat"));
    assert_eq!(PROTOCOL_VERSION, CHAT_SINCE);
    let all: Vec<String> = CAPABILITIES.iter().map(|c| c.to_string()).collect();
    assert_eq!(daemon_version(PROTOCOL_VERSION, &all), CHAT_SINCE);
    let before: Vec<String> = all.into_iter().filter(|c| c != "chat").collect();
    assert_eq!(daemon_version(PROTOCOL_VERSION, &before), CHAT_SINCE - 1);
}
