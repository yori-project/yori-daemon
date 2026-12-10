//! The structure documents in major 1: how many tabs and pinned items a
//! daemon keeps unseen goes each way and holds its golden bytes (every
//! other value of the area is sampled with the rest, `messages`), and a
//! value of theirs this build can't read refuses that message alone,
//! naming it.

use super::golden;
use crate::m1::{Refusal, Request, Told, decode_request, decode_told, encode_server};
use crate::wire::yori::client::m1 as wire;
use crate::{Axis, Part, Pin, Pinned, Pins, ServerMsg, SessionInfo, Structure, Tab};
use prost::Message as _;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

fn shared_session(structure: Structure) -> SessionInfo {
    SessionInfo {
        id: 7,
        name: "api".into(),
        members: Vec::new(),
        terminals: Vec::new(),
        structure,
        role: None,
        shared: true,
    }
}

#[test]
fn the_tabs_and_pinned_items_kept_unseen_go_each_way_and_hold_their_golden_bytes() {
    let tab = Tab {
        id: 10,
        parts: vec![
            Part::Split { id: 11, axis: Axis::Down, ratio: 2500 },
            Part::Pane { id: 12, terminal: 1 },
            Part::Pane { id: 13, terminal: 2 },
        ],
    };
    let structure = Structure { tabs: vec![tab], read_only: None, kept_unseen: 3 };
    let pinned = vec![Pinned::Pin(Pin { id: 20, path: "/src/api".into() })];
    let pins = Pins { pinned, read_only: None, kept_unseen: 2 };
    let snapshot = ServerMsg::Snapshot {
        id: Some(4),
        epoch: 1,
        seq: 9,
        sessions: vec![shared_session(structure)],
        pins: Some(pins),
    };
    let said = encode_server(0, &snapshot).expect("major 1 carries it");
    golden().check("structure/kept-unseen.bin", &said);
    let read = decode_told(&golden().read("structure/kept-unseen.bin")).unwrap();
    assert_eq!(read, Told::Message { channel: 0, msg: snapshot });
}

const NO_EDIT: &str = "an edit that is missing, or of a kind this release doesn't know";

fn request(id: u64, message: ToDaemon) -> Vec<u8> {
    wire::ToDaemon { channel: 0, id, message: Some(message) }.encode_to_vec()
}

fn refused(frame: &[u8]) -> Refusal {
    match decode_request(frame).unwrap() {
        Request::Refused(refusal) => refusal,
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn an_edit_this_build_cant_read_is_refused_alone_on_its_id_naming_why() {
    let ratio = wire::arrange::SetRatio { split: 3, ratio: 70_000 };
    let arrange = wire::Arrange { session: "api".into(), edit: Some(wire::arrange::Edit::SetRatio(ratio)) };
    assert_eq!(refused(&request(4, ToDaemon::Arrange(arrange))).why, "a split's ratio 70000 is past 65535");
    let none = wire::Arrange { session: "api".into(), edit: None };
    assert_eq!(refused(&request(5, ToDaemon::Arrange(none))), Refusal { id: 5, why: NO_EDIT.into() });
    let split = wire::arrange::Split { pane: 1, axis: 9, split: 2, new: 3, terminal: 4 };
    let arrange = wire::Arrange { session: "api".into(), edit: Some(wire::arrange::Edit::Split(split)) };
    assert_eq!(refused(&request(6, ToDaemon::Arrange(arrange))).why, "axis 9 isn't one this release knows");
    let pins = wire::EditPins { edit: None };
    assert_eq!(refused(&request(7, ToDaemon::EditPins(pins))).why, NO_EDIT);
}

fn told(id: u64, message: FromDaemon) -> Vec<u8> {
    wire::FromDaemon { channel: 0, id, message: Some(message) }.encode_to_vec()
}

fn event(change: wire::change::Change) -> Vec<u8> {
    told(0, FromDaemon::Event(wire::Event { seq: 3, change: Some(wire::Change { change: Some(change) }) }))
}

/// Why `frame`, an event, has a change this client can't read.
fn change_unread(frame: &[u8]) -> String {
    match decode_told(frame).unwrap() {
        Told::ChangeUnread { seq: 3, why } => why,
        other => panic!("read as {other:?}"),
    }
}

#[test]
fn a_change_of_the_structure_this_build_cant_read_is_one_to_read_again_naming_why() {
    let split = wire::structure::part::Split { id: 2, axis: 7, ratio: 5000 };
    let part = wire::structure::Part { kind: Some(wire::structure::part::Kind::Split(split)) };
    let tab = wire::structure::Tab { id: 1, parts: vec![part] };
    let structure = wire::Structure { tabs: vec![tab], read_only: None, kept_unseen: 0 };
    let later_axis = wire::SessionStructure { session: 7, structure: Some(structure) };
    let why = change_unread(&event(wire::change::Change::Structure(later_axis)));
    assert!(why.contains("tab #0000000000000001") && why.contains("axis 7"), "{why}");

    let pinned = wire::pins::Pinned { item: None };
    let pins = wire::Pins { pinned: vec![pinned], read_only: None, kept_unseen: 0 };
    let why = change_unread(&event(wire::change::Change::Pins(pins)));
    assert!(why.contains("neither a pin nor a group"), "{why}");

    let nobody = wire::TakenPrivate { session: 7, terminal: 5, by: None, to: Some(8) };
    assert_eq!(change_unread(&event(wire::change::Change::TakenPrivate(nobody))), "who took the terminal is missing");
}

#[test]
fn a_listed_session_without_its_structure_leaves_the_answer_unread_on_its_id() {
    let session = wire::SessionInfo { id: 7, name: "api".into(), ..Default::default() };
    let joined = told(9, FromDaemon::Joined(wire::Joined { session: Some(session) }));
    let Told::Unreadable { id: 9, why, .. } = decode_told(&joined).unwrap() else { panic!("read") };
    assert_eq!(why, "the session's structure is missing");
}
