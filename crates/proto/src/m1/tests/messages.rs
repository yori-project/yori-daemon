//! Every message of sessions and terminals in major 1, sampled with every
//! variant of every enum inside it: each goes each way, reads back as what
//! major 1 says of it, and holds its golden bytes (`client/<message>.bin`
//! and `daemon/<message>.bin`, its frames one after another, each its
//! length first), which every later release of the major must read alike.

use super::golden;
use crate::m1::areas;
use crate::m1::{Request, Told, decode_request, decode_told, encode_client, encode_server};
use crate::{Change, ClientMsg, DaemonStatus, ServerMsg, SessionInfo, Structure};
use yori_golden::{samples_of_variant, variant_names};

/// The channel a terminal's messages go on in these samples.
const CHANNEL: u16 = 3;

#[test]
fn every_request_major_1_carries_goes_each_way_and_holds_its_golden_bytes() {
    let mut carried = Vec::new();
    for (number, name) in variant_names::<ClientMsg>().iter().enumerate() {
        let samples: Vec<ClientMsg> = samples_of_variant(number);
        let frames: Vec<Vec<u8>> =
            samples.iter().filter_map(|msg| encode_client(channel(msg.is_request()), msg)).collect();
        if frames.is_empty() {
            continue;
        }
        assert_eq!(frames.len(), samples.len(), "{name}: major 1 carries only some");
        let file = format!("client/{name}.bin");
        golden().check(&file, &in_a_row(&frames));
        let read: Vec<ClientMsg> = apart(&golden().read(&file)).into_iter().map(|frame| asked(&file, frame)).collect();
        assert_eq!(read, samples, "{file}: read otherwise");
        carried.push(*name);
    }
    assert_eq!(sorted(carried), sorted(areas::carried().0));
}

#[test]
fn every_message_to_a_client_major_1_carries_goes_each_way_and_holds_its_golden_bytes() {
    let mut carried = Vec::new();
    for (number, name) in variant_names::<ServerMsg>().iter().enumerate() {
        let samples: Vec<ServerMsg> =
            samples_of_variant::<ServerMsg>(number).into_iter().filter(|msg| !is_a_change_not_carried(msg)).collect();
        let frames: Vec<Vec<u8>> =
            samples.iter().filter_map(|msg| encode_server(channel(msg.id().is_some()), msg)).collect();
        if frames.is_empty() {
            continue;
        }
        assert_eq!(frames.len(), samples.len(), "{name}: major 1 carries only some");
        let file = format!("daemon/{name}.bin");
        golden().check(&file, &in_a_row(&frames));
        let read: Vec<ServerMsg> = apart(&golden().read(&file)).into_iter().map(|frame| told(&file, frame)).collect();
        let said: Vec<ServerMsg> = samples.into_iter().map(as_major_1_says).collect();
        assert_eq!(read, said, "{file}: read otherwise");
        carried.push(*name);
    }
    assert_eq!(sorted(carried), sorted(areas::carried().1));
}

/// An event whose change no area of major 1 carries yet is said with no
/// change at all: its client reads it as one it can't read, and subscribes
/// again.
#[test]
fn an_event_of_a_change_major_1_doesnt_carry_yet_is_said_without_it_and_read_as_unread() {
    let not_carried: Vec<ServerMsg> =
        samples_of_variant::<ServerMsg>(event_variant()).into_iter().filter(is_a_change_not_carried).collect();
    assert!(!not_carried.is_empty());
    for msg in not_carried {
        let frame = encode_server(0, &msg).expect("the event is said");
        assert!(matches!(decode_told(&frame), Ok(Told::ChangeUnread { .. })), "{msg:?}");
    }
}

fn sorted(mut names: Vec<&str>) -> Vec<&str> {
    names.sort_unstable();
    names
}

fn channel(on_channel_0: bool) -> u16 {
    if on_channel_0 { 0 } else { CHANNEL }
}

fn asked(file: &str, frame: &[u8]) -> ClientMsg {
    match decode_request(frame) {
        Ok(Request::Message { msg, .. }) => msg,
        other => panic!("{file}: read as {other:?}"),
    }
}

fn told(file: &str, frame: &[u8]) -> ServerMsg {
    match decode_told(frame) {
        Ok(Told::Message { msg, .. }) => msg,
        other => panic!("{file}: read as {other:?}"),
    }
}

fn event_variant() -> usize {
    variant_names::<ServerMsg>().iter().position(|name| *name == "Event").expect("events")
}

/// An event of a change no area of major 1 carries yet.
fn is_a_change_not_carried(msg: &ServerMsg) -> bool {
    matches!(msg, ServerMsg::Event { change, .. } if areas::wire_change(change).is_none())
}

/// `msg` as major 1 says it: without what areas built later carry (a
/// session's tabs, the pins) and legacy's numbers of a build, a build's
/// version its release alone, and a terminal's id always told.
fn as_major_1_says(msg: ServerMsg) -> ServerMsg {
    match msg {
        ServerMsg::Snapshot { id, epoch, seq, sessions, .. } => {
            ServerMsg::Snapshot { id, epoch, seq, sessions: sessions.into_iter().map(untabbed).collect(), pins: None }
        }
        ServerMsg::Joined { id, session } => ServerMsg::Joined { id, session: untabbed(session) },
        ServerMsg::Event { seq, change: Change::SessionAdded(session) } => {
            ServerMsg::Event { seq, change: Change::SessionAdded(untabbed(session)) }
        }
        ServerMsg::Status { id, status, limits } => ServerMsg::Status { id, status: as_status_says(status), limits },
        ServerMsg::Attached { id, terminal, cols, rows, screen, terminal_id } => {
            ServerMsg::Attached { id, terminal, cols, rows, screen, terminal_id: Some(terminal_id.unwrap_or(0)) }
        }
        other => super::access::as_major_1_says(other),
    }
}

fn untabbed(session: SessionInfo) -> SessionInfo {
    SessionInfo { structure: Structure::default(), ..session }
}

fn as_status_says(status: DaemonStatus) -> DaemonStatus {
    let holders = status.holders.into_iter().map(|h| crate::HolderInfo { generation: 0, revision: 0, ..h }).collect();
    DaemonStatus { holders, ..status }
}

/// `frames` one after another, each its length (four bytes, big-endian)
/// first.
fn in_a_row(frames: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for frame in frames {
        bytes.extend(u32::try_from(frame.len()).unwrap().to_be_bytes());
        bytes.extend(frame);
    }
    bytes
}

/// The frames of `in_a_row`'s bytes.
fn apart(mut bytes: &[u8]) -> Vec<&[u8]> {
    let mut frames = Vec::new();
    while let Some((length, rest)) = bytes.split_first_chunk::<4>() {
        let (frame, after) = rest.split_at(u32::from_be_bytes(*length) as usize);
        frames.push(frame);
        bytes = after;
    }
    frames
}
