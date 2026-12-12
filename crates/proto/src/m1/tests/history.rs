//! Each session's history in major 1: what an entry records this build
//! can't read (none said, a later release's case, a role or a person that
//! isn't one) leaves the whole answer, or the new entry, unread, naming
//! why, and a page asked for past the most a daemon gives is asked for as
//! it is, the daemon holding it at its most. Every value of the area is
//! sampled with the rest (`messages`).

use crate::m1::{Request, Told, decode_request, decode_told, encode_client};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, MAX_HISTORY_PAGE};
use prost::Message as _;
use wire::from_daemon::Message as FromDaemon;
use wire::happened::{Joined, Left, What};

/// The envelope's field of `HistoryPage`, and of `HistoryAdded`.
const PAGE: u32 = 260;
const ADDED: u32 = 262;

fn told(id: u64, message: FromDaemon) -> Vec<u8> {
    wire::FromDaemon { channel: 0, id, message: Some(message) }.encode_to_vec()
}

fn kai() -> wire::Person {
    wire::Person { name: "kai".into(), fingerprint: Some(vec![7; 8]), you: false, this_device: false }
}

fn entry(number: u64, what: Option<What>) -> wire::HistoryEntry {
    wire::HistoryEntry { number, at: 1_700_000_000_000, what: Some(wire::Happened { what }) }
}

fn left(who: wire::Person) -> Option<What> {
    Some(What::Left(Left { who: Some(who) }))
}

/// Why the page `entries`, answering request 9, can't be read.
fn page_unread(entries: Vec<wire::HistoryEntry>) -> String {
    let page = told(9, FromDaemon::SessionHistory(wire::HistoryPage { entries, more: false }));
    match decode_told(&page).unwrap() {
        Told::Unreadable { channel: 0, id: 9, field: PAGE, why } => why,
        other => panic!("read as {other:?}"),
    }
}

#[test]
fn a_page_with_an_entry_this_build_cant_read_is_its_requests_answer_unread_naming_why() {
    let readable = entry(1, left(kai()));
    let unreadable = [
        (entry(2, None), "what happened, missing or of a kind this release doesn't know"),
        (
            wire::HistoryEntry { what: None, ..entry(2, None) },
            "what happened, missing or of a kind this release doesn't know",
        ),
        (entry(2, Some(What::Left(Left { who: None }))), "who it was is missing"),
        (entry(2, left(wire::Person { fingerprint: Some(vec![7; 7]), ..kai() })), "a fingerprint of 7 bytes, not 8"),
        (entry(2, Some(What::Joined(Joined { who: Some(kai()), role: 9, invite: None }))), "role 9 isn't one"),
    ];
    for (entry, words) in unreadable {
        let why = page_unread(vec![readable.clone(), entry]);
        assert!(why.contains(words), "{why}: not {words}");
    }
}

/// A later release's case of `Happened` (its field 900, a varint) arrives
/// as none: read as one this build can't read, never as some other entry.
#[test]
fn a_later_releases_entry_is_read_as_one_this_build_cant_read() {
    let later = [0xa0, 0x38, 0x01];
    let entry = [&[0x08, 2, 0x1a, later.len() as u8][..], &later].concat();
    let added = [&[0x08, 7, 0x12, entry.len() as u8][..], &entry].concat();
    // The envelope's `history_added`, field 262: its tag, 2098, in two bytes.
    let frame = [&[0xb2, 0x10][..], &[added.len() as u8], &added].concat();
    let Told::Unreadable { channel: 0, id: 0, field: ADDED, why } = decode_told(&frame).unwrap() else {
        panic!("read")
    };
    assert_eq!(why, "what happened, missing or of a kind this release doesn't know");
    let empty = told(0, FromDaemon::HistoryAdded(wire::HistoryAdded { session: 7, entry: None }));
    let Told::Unreadable { why, .. } = decode_told(&empty).unwrap() else { panic!("read") };
    assert_eq!(why, "the new entry is missing");
}

#[test]
fn a_page_asked_for_past_the_most_is_asked_for_as_it_is() {
    for limit in [0, MAX_HISTORY_PAGE + 1, u32::MAX] {
        let asked = ClientMsg::SessionHistory { id: 3, session: "#0000000000000007".into(), before: Some(4), limit };
        let frame = encode_client(0, &asked).expect("major 1 carries it");
        assert_eq!(decode_request(&frame).unwrap(), Request::Message { channel: 0, msg: asked });
    }
}
