//! Every message major 1 carries, of every area, sampled with every
//! variant of every enum inside it: each goes each way, reads back as what
//! major 1 says of it, and holds its golden bytes (`client/<message>.bin`
//! and `daemon/<message>.bin`, its frames one after another, each its
//! length first), which every later release of the major must read alike:
//! in the folder of the release that added it ([`ADDED`]), else of the
//! major's first, and the samples a later release added inside it (a new
//! case of an enum it holds) in that release's folder ([`kept`]).

use super::{FIRST, golden_of};
use crate::m1::areas;
use crate::m1::{Request, Told, decode_request, decode_told, encode_client, encode_server};
use crate::{ClientMsg, DaemonStatus, ServerMsg};
use yori_golden::{samples_of_variant, variant_names};

/// The channel a terminal's messages go on in these samples.
const CHANNEL: u16 = 3;

/// Each message added to the major after its first release, and the
/// release that added it.
const ADDED: [(&str, &str); 2] = [("FilesNotRead", "0.1.3"), ("EndChecked", "0.1.4")];

/// The major's releases, oldest first, the one being built last.
const RELEASES: [&str; 3] = [FIRST, "0.1.3", "0.1.4"];

/// `frames`, a message's samples, held to the golden file `file` of each
/// release from the one that added the message on: each holds the samples
/// that release added (the message's own, then those of each case a later
/// release added inside it), after the earlier ones, which never change.
/// The frames they hold, one after another.
fn kept(name: &str, file: &str, frames: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let added = ADDED.iter().find(|(added, _)| *added == name).map_or(FIRST, |(_, release)| release);
    let from = RELEASES.iter().position(|r| *r == added).expect("a release of the major");
    let (earlier, building) = RELEASES[from..].split_at(RELEASES.len() - from - 1);
    let mut held: Vec<Vec<u8>> = Vec::new();
    for release in earlier.iter().map(|r| golden_of(r)).filter(|g| g.has(file)) {
        held.extend(apart(&release.read(file)).into_iter().map(<[u8]>::to_vec));
    }
    assert!(frames.starts_with(&held), "{file}: a release's samples changed");
    if frames.len() > held.len() || held.is_empty() {
        let building = golden_of(building[0]);
        building.check(file, &in_a_row(&frames[held.len()..]));
        held.extend(apart(&building.read(file)).into_iter().map(<[u8]>::to_vec));
    }
    held
}

#[test]
fn every_request_major_1_carries_goes_each_way_and_holds_its_golden_bytes() {
    let mut carried = Vec::new();
    for (number, name) in variant_names::<ClientMsg>().iter().enumerate() {
        let samples: Vec<ClientMsg> =
            samples_of_variant(number).into_iter().map(super::files::asked_within_a_second).collect();
        let frames: Vec<Vec<u8>> =
            samples.iter().filter_map(|msg| encode_client(channel(msg.is_request()), msg)).collect();
        if frames.is_empty() {
            continue;
        }
        assert_eq!(frames.len(), samples.len(), "{name}: major 1 carries only some");
        let file = format!("client/{name}.bin");
        let read: Vec<ClientMsg> = kept(name, &file, &frames).iter().map(|frame| asked(&file, frame)).collect();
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
            samples_of_variant(number).into_iter().map(super::files::told_within_a_second).collect();
        let frames: Vec<Vec<u8>> =
            samples.iter().filter_map(|msg| encode_server(channel(msg.id().is_some()), msg)).collect();
        if frames.is_empty() {
            continue;
        }
        assert_eq!(frames.len(), samples.len(), "{name}: major 1 carries only some");
        let file = format!("daemon/{name}.bin");
        let read: Vec<ServerMsg> = kept(name, &file, &frames).iter().map(|frame| told(&file, frame)).collect();
        let said: Vec<ServerMsg> = samples.into_iter().map(as_major_1_says).collect();
        assert_eq!(read, said, "{file}: read otherwise");
        carried.push(*name);
    }
    assert_eq!(sorted(carried), sorted(areas::carried().1));
}

/// An event whose change is a case this release doesn't know (a later
/// release's), or none at all (as one no area of major 1 carries is said),
/// is one its client can't read, on its seq: it subscribes again.
#[test]
fn an_event_of_a_change_this_release_doesnt_know_or_unset_is_read_as_unread() {
    // `Change`'s field 900, a varint: a case no release has.
    let later = [0xa0, 0x38, 0x01];
    for change in [&later[..], &[]] {
        // `Event { seq: 3, change }`, then the envelope's `event` (field 12).
        let event = [&[0x08, 3, 0x12, change.len() as u8][..], change].concat();
        let frame = [&[0x62, event.len() as u8][..], &event].concat();
        assert!(matches!(decode_told(&frame), Ok(Told::ChangeUnread { seq: 3, .. })), "{change:?}");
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

/// `msg` as major 1 says it: without legacy's numbers of a build, a
/// build's version its release alone, and a terminal's id always told.
fn as_major_1_says(msg: ServerMsg) -> ServerMsg {
    match msg {
        ServerMsg::Status { id, status, limits } => ServerMsg::Status { id, status: as_status_says(status), limits },
        ServerMsg::Attached { id, terminal, cols, rows, screen, terminal_id } => {
            ServerMsg::Attached { id, terminal, cols, rows, screen, terminal_id: Some(terminal_id.unwrap_or(0)) }
        }
        other => super::files::as_major_1_says(super::access::as_major_1_says(other)),
    }
}

fn as_status_says(status: DaemonStatus) -> DaemonStatus {
    let holders = status.holders.into_iter().map(|h| crate::HolderInfo { generation: 0, revision: 0, ..h }).collect();
    DaemonStatus { holders, ..status }
}

/// `frames` one after another, each its length (four bytes, big-endian)
/// first.
pub(super) fn in_a_row(frames: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for frame in frames {
        bytes.extend(u32::try_from(frame.len()).unwrap().to_be_bytes());
        bytes.extend(frame);
    }
    bytes
}

/// The frames of `in_a_row`'s bytes.
pub(super) fn apart(mut bytes: &[u8]) -> Vec<&[u8]> {
    let mut frames = Vec::new();
    while let Some((length, rest)) = bytes.split_first_chunk::<4>() {
        let (frame, after) = rest.split_at(u32::from_be_bytes(*length) as usize);
        frames.push(frame);
        bytes = after;
    }
    frames
}
