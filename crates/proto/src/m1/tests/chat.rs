//! Chat's values checked as they become Yori's own: a device that isn't a
//! whole key, a `next` of another length, a reason or a case this build
//! doesn't know, or what a message requires missing, refuses that message
//! alone, naming what was wrong; an answer that can't be read keeps the id
//! of the request it answers. More key packages than may be given are
//! refused before they are read, as a value.

use crate::m1::{Refusal, Request, Told, decode_request, decode_told};
use crate::wire::yori::client::m1 as wire;
use crate::{ChatRefusal, ClientMsg, ServerMsg};
use prost::Message as _;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

fn request(id: u64, message: ToDaemon) -> Vec<u8> {
    wire::ToDaemon { channel: 0, id, message: Some(message) }.encode_to_vec()
}

/// Why the request `message`, said with id 6, was refused by itself.
fn refused(message: ToDaemon) -> String {
    match decode_request(&request(6, message)).unwrap() {
        Request::Refused(Refusal { id: 6, why }) => why,
        other => panic!("read as {other:?}"),
    }
}

/// Why `message`, answering request 8 on channel 0, can't be read.
fn unreadable(message: FromDaemon) -> String {
    let frame = wire::FromDaemon { channel: 0, id: 8, message: Some(message) }.encode_to_vec();
    match decode_told(&frame).unwrap() {
        Told::Unreadable { channel: 0, id: 8, why, .. } => why,
        other => panic!("read as {other:?}"),
    }
}

#[test]
fn a_device_that_isnt_a_whole_key_refuses_the_request_naming_its_length() {
    let asked = wire::ChatKeyPackage { session: "api".into(), device: vec![7; 31] };
    assert_eq!(refused(ToDaemon::ChatKeyPackage(asked)), "a device of 31 bytes, not 32");
    let history = wire::chat_post::History { to: vec![7; 33], piece: vec![1] };
    let post = wire::chat_post::Post { what: Some(wire::chat_post::post::What::History(history)) };
    let posted = wire::ChatPost { session: "api".into(), post: Some(post) };
    assert_eq!(refused(ToDaemon::ChatPost(posted)), "a device of 33 bytes, not 32");
}

#[test]
fn a_post_of_nothing_or_of_a_later_releases_kind_is_refused() {
    let none = wire::ChatPost { session: "api".into(), post: None };
    assert_eq!(refused(ToDaemon::ChatPost(none)), "the post is missing");
    let unset = wire::ChatPost { session: "api".into(), post: Some(wire::chat_post::Post { what: None }) };
    assert_eq!(refused(ToDaemon::ChatPost(unset)), "what is posted is missing");
}

#[test]
fn a_reason_it_cant_follow_this_build_doesnt_know_is_refused() {
    let report = |why| wire::ChatCannotFollow { session: "api".into(), chat: vec![1], epoch: 2, why };
    let why = refused(ToDaemon::ChatCannotFollow(report(9)));
    assert!(why.contains("reason 9"), "{why}");
    let why = refused(ToDaemon::ChatCannotFollow(report(0)));
    assert!(why.contains("missing"), "{why}");
}

/// A status naming a `next` of another length, a device that isn't a
/// whole key, a reason to wait this build doesn't know, or none at all:
/// the watch it answers is answered so, never left waiting.
#[test]
fn a_status_that_cant_be_read_answers_its_watch_so() {
    use wire::chat_status::{Chat, Unopened, Waits};
    let watching = |chat| {
        let status = Some(wire::ChatStatus { chat });
        FromDaemon::ChatWatching(wire::ChatWatching { status, session: 1, held: 0 })
    };
    let short_next = Chat::Unopened(Unopened { relay: vec![1], next: vec![3; 15] });
    assert_eq!(unreadable(watching(Some(short_next))), "the next chat's id of 15 bytes, not 16");
    let later_wait = Chat::Waits(Waits { why: 9, waited: 0 });
    let why = unreadable(watching(Some(later_wait)));
    assert!(why.contains("reason 9"), "{why}");
    assert_eq!(unreadable(watching(None)), "the session's chat is missing");
    let info = wire::ChatInfo { devices: vec![vec![1; 32], vec![2; 5]], ..Default::default() };
    let open = Chat::Open(wire::chat_status::Open { relay: vec![1], info: Some(info) });
    assert_eq!(unreadable(watching(Some(open))), "a device of 5 bytes, not 32");
}

/// A refusal for a reason of a later release (a case of its `oneof` this
/// build doesn't know arrives unset) answers its request as one that
/// couldn't be read.
#[test]
fn a_refusal_for_a_reason_this_build_doesnt_know_answers_its_request_so() {
    let mut frame = wire::FromDaemon { channel: 0, id: 8, message: None }.encode_to_vec();
    // `chat_refused` (116), holding its field 90, which no release has.
    frame.extend([0xa2, 0x07, 3, 0xd2, 0x05, 0]);
    match decode_told(&frame).unwrap() {
        Told::Unreadable { channel: 0, id: 8, why, .. } => assert_eq!(why, "why it was refused is missing"),
        other => panic!("read as {other:?}"),
    }
}

/// An item that says nothing of what it is, or holds a case this build
/// doesn't know, is refused naming what is missing: what the item is.
#[test]
fn an_item_of_nothing_names_what_it_lacks() {
    let item = |what| FromDaemon::ChatItem(wire::ChatItem { order: 1, at: 2, what });
    assert_eq!(unreadable(item(None)), "what the item is is missing");
    let empty = Some(wire::chat_item::Passed { what: None });
    assert_eq!(unreadable(item(empty)), "what the item is is missing");
}

/// More key packages than a device may give are refused before any is
/// read, as the chat relay refuses them, as a value naming the most; as
/// many as it may give are read.
#[test]
fn more_key_packages_than_a_device_may_give_are_refused_as_too_big() {
    let given = |count| {
        let packages = vec![vec![1]; count];
        ToDaemon::ChatKeyPackages(wire::ChatKeyPackages { session: "api".into(), packages })
    };
    let most = crate::chat::MAX_KEY_PACKAGES;
    let refusal = ChatRefusal::TooBig { most: u32::try_from(most).unwrap() };
    let past = decode_request(&request(6, given(most + 1))).unwrap();
    assert_eq!(past, Request::Answered(Box::new(ServerMsg::ChatRefused { id: 6, refusal })));
    let Request::Message { msg: ClientMsg::ChatKeyPackages { packages, .. }, .. } =
        decode_request(&request(6, given(most))).unwrap()
    else {
        panic!("as many as it may give weren't read")
    };
    assert_eq!(packages.len(), most);
}
