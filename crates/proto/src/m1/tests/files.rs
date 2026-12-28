//! Exec, files, put, worktrees and updates in major 1: a time read in
//! whole seconds where Yori's own keeps seconds, a file's times exact, a
//! folder's entry of a later release's kind read as anything else, and a
//! case missing or a value of a later release refusing that message alone,
//! naming what was wrong.

use crate::m1::times::{ms_of, seconds_of};
use crate::m1::{Refusal, Request, Told, decode_request, decode_told, encode_client, encode_server};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, Entry, EntryKind, FileInfo, Modified, ServerMsg, Stamp, UpdateReport};
use prost::Message as _;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

/// `msg` as major 1 says it: when an update started, in milliseconds since
/// 1970, so one past what they hold (only a sample's) is the latest they
/// do.
pub(super) fn as_major_1_says(msg: ServerMsg) -> ServerMsg {
    match msg {
        ServerMsg::LastUpdate { id, update } => ServerMsg::LastUpdate {
            id,
            update: update.map(|u| UpdateReport { started: seconds_of(ms_of(u.started)), ..u }),
        },
        other => other,
    }
}

/// `msg` with each file time's nanoseconds within a second, as a file's
/// are: a sample's numbers are near their type's limit, past any second's,
/// which major 1 refuses.
pub(super) fn asked_within_a_second(msg: ClientMsg) -> ClientMsg {
    match msg {
        ClientMsg::WriteFile { id, path, size, unchanged } => {
            ClientMsg::WriteFile { id, path, size, unchanged: unchanged.map(stamp_within_a_second) }
        }
        ClientMsg::EditFile { id, path, edits, unchanged } => {
            ClientMsg::EditFile { id, path, edits, unchanged: unchanged.map(stamp_within_a_second) }
        }
        other => other,
    }
}

/// [`asked_within_a_second`], of a message to a client.
pub(super) fn told_within_a_second(msg: ServerMsg) -> ServerMsg {
    match msg {
        ServerMsg::Edited { id, file } => ServerMsg::Edited { id, file: file_within_a_second(file) },
        ServerMsg::Reading { id, file } => ServerMsg::Reading { id, file: file_within_a_second(file) },
        ServerMsg::Written { file } => ServerMsg::Written { file: file_within_a_second(file) },
        other => other,
    }
}

fn stamp_within_a_second(s: Stamp) -> Stamp {
    Stamp { modified: within_a_second(s.modified), changed: within_a_second(s.changed), ..s }
}

fn file_within_a_second(f: FileInfo) -> FileInfo {
    FileInfo { modified: within_a_second(f.modified), changed: within_a_second(f.changed), ..f }
}

fn within_a_second(m: Modified) -> Modified {
    Modified { nanos: m.nanos % 1_000_000_000, ..m }
}

/// What a client reads of `message`, on channel 0 answering request 8.
fn told(message: FromDaemon) -> Told {
    decode_told(&wire::FromDaemon { channel: 0, id: 8, message: Some(message) }.encode_to_vec()).unwrap()
}

/// Why `message`, answering request 8, can't be read by a client.
fn unreadable(message: FromDaemon) -> String {
    match told(message) {
        Told::Unreadable { channel: 0, id: 8, why, .. } => why,
        other => panic!("read as {other:?}"),
    }
}

#[test]
fn a_files_times_go_each_way_exactly_before_1970_too() {
    let early = Modified { secs: -86_400, nanos: 999_999_999 };
    let stamp = Stamp { size: 120, modified: early, inode: 4242, changed: Modified { secs: 1_730_800_000, nanos: 1 } };
    let msg = ClientMsg::WriteFile { id: 2, path: "/a".into(), size: 3, unchanged: Some(stamp) };
    let frame = encode_client(0, &msg).expect("major 1 carries it");
    assert_eq!(decode_request(&frame).unwrap(), Request::Message { channel: 0, msg });
}

#[test]
fn a_stamp_or_a_file_missing_a_time_or_past_a_seconds_nanoseconds_refuses_that_message_alone() {
    let stamp = wire::Stamp { size: 1, modified: None, inode: 2, changed: Some(wire::Modified::default()) };
    let write =
        ToDaemon::WriteFile(wire::WriteFile { path: "/a".into(), size: 1, unchanged: Some(stamp), create_new: false });
    let frame = wire::ToDaemon { channel: 0, id: 6, message: Some(write) }.encode_to_vec();
    let Request::Refused(Refusal { id: 6, why }) = decode_request(&frame).unwrap() else { panic!("not refused") };
    assert_eq!(why, "the file's modification time is missing");
    assert_eq!(unreadable(FromDaemon::Edited(wire::Edited { file: None })), "the file is missing");
    let past = Some(wire::Modified { secs: 1, nanos: 1_000_000_000 });
    let file = wire::FileInfo { modified: past, changed: Some(wire::Modified::default()), ..Default::default() };
    assert_eq!(
        unreadable(FromDaemon::Edited(wire::Edited { file: Some(file) })),
        "the file's modification time has 1000000000 nanoseconds, past 999999999"
    );
}

#[test]
fn a_folders_entry_of_a_kind_this_build_doesnt_know_is_anything_else() {
    let entry = |kind: i32| wire::FolderEntry { name: "x".into(), kind, size: 4, link: true };
    let listing = wire::FolderListing { folder: "/f".into(), entries: vec![entry(9)], cut: false };
    let Told::Message { msg: ServerMsg::Listing { entries, .. }, .. } = told(FromDaemon::Listing(listing)) else {
        panic!("not a listing")
    };
    assert_eq!(entries, [Entry { name: "x".into(), kind: EntryKind::Other, size: 4, link: true }]);
    let listing = wire::FolderListing { folder: "/f".into(), entries: vec![entry(0)], cut: false };
    assert_eq!(unreadable(FromDaemon::Listing(listing)), "what the entry \"x\" is is missing");
}

#[test]
fn an_execs_output_from_a_stream_this_build_doesnt_know_is_unreadable() {
    let output = wire::ExecOutput { stream: 7, bytes: b"x".to_vec() };
    assert_eq!(unreadable(FromDaemon::ExecOutput(output)), "output 7 isn't one this release knows");
}

#[test]
fn a_worktree_or_a_removal_missing_a_case_is_unreadable_naming_it() {
    let worktree = wire::Worktree { path: "/w".into(), ..Default::default() };
    let repository = wire::Repository { path: "/r".into(), worktrees: vec![worktree], ..Default::default() };
    let list = wire::WorktreeList { repositories: vec![repository], ..Default::default() };
    assert_eq!(unreadable(FromDaemon::WorktreeList(list)), "what the worktree has checked out is missing");
    let removed = wire::WorktreeRemoved { branch: Some(wire::BranchOutcome { outcome: None }), generation: 3 };
    assert_eq!(unreadable(FromDaemon::WorktreeRemoved(removed)), "what became of the branch is missing");
}

#[test]
fn when_an_update_started_is_said_in_milliseconds_and_read_in_seconds() {
    let report = UpdateReport { asked: None, started: 1_700_000_000, ended: None };
    let msg = ServerMsg::LastUpdate { id: 8, update: Some(report) };
    let frame = encode_server(0, &msg).expect("major 1 carries it");
    let wire::FromDaemon { message: Some(FromDaemon::LastUpdate(said)), .. } =
        wire::FromDaemon::decode(&frame[..]).unwrap()
    else {
        panic!("not the last update")
    };
    assert_eq!(said.update.as_ref().map(|u| u.started), Some(1_700_000_000_000));
    assert_eq!(told(FromDaemon::LastUpdate(said)), Told::Message { channel: 0, msg });
    let ended = wire::UpdateReport { ended: Some(wire::UpdateEnd { end: None }), ..Default::default() };
    let unset = FromDaemon::LastUpdate(wire::LastUpdateReport { update: Some(ended) });
    assert_eq!(unreadable(unset), "how the update ended is missing");
}

/// A refusal of a listing or a read for nothing at its path goes each way
/// with the path; a path that isn't UTF-8 refuses
/// that message alone, naming it.
#[test]
fn nothing_at_a_path_goes_each_way_and_a_path_that_isnt_utf8_is_unreadable() {
    let msg = ServerMsg::Refused { id: 8, refusal: crate::Refusal::NotThere { path: "/home/kai/gone".into() } };
    let frame = encode_server(0, &msg).expect("major 1 carries it");
    let wire::FromDaemon { message: Some(FromDaemon::Refusal(said)), .. } =
        wire::FromDaemon::decode(&frame[..]).unwrap()
    else {
        panic!("not a refusal")
    };
    let not_there = wire::refusal::NotThere { path: b"/home/kai/gone".to_vec() };
    assert_eq!(said.why, Some(wire::refusal::Why::NotThere(not_there)));
    assert_eq!(decode_told(&frame).unwrap(), Told::Message { channel: 0, msg });
    let why = Some(wire::refusal::Why::NotThere(wire::refusal::NotThere { path: vec![b'/', 0xff] }));
    assert_eq!(unreadable(FromDaemon::Refusal(wire::Refusal { why })), "the path not there isn't UTF-8");
}

/// The last message of a transfer that failed carries why as a value where
/// there is one, beside the words every client reads.
#[test]
fn a_failed_transfers_value_goes_each_way_beside_its_words() {
    let there = crate::Refusal::AlreadyExists { path: "/home/kai/new".into() };
    for refusal in [None, Some(there)] {
        let failed = ServerMsg::Failed { message: "/home/kai/new already exists".into(), refusal };
        let frame = encode_server(3, &failed).unwrap();
        let Told::Message { channel: 3, msg } = decode_told(&frame).unwrap() else { panic!("not a message") };
        assert_eq!(msg, failed);
    }
}

/// A value a later release added is left out: the words still say why.
#[test]
fn a_failed_transfer_for_a_reason_no_release_has_is_told_in_its_words() {
    let failed = wire::TransferFailed { message: "no".into(), refusal: Some(wire::Refusal { why: None }) };
    let frame = wire::FromDaemon { channel: 3, id: 0, message: Some(FromDaemon::Failed(failed)) }.encode_to_vec();
    let Told::Message { msg, .. } = decode_told(&frame).unwrap() else { panic!("not a message") };
    assert_eq!(msg, ServerMsg::Failed { message: "no".into(), refusal: None });
}

#[test]
fn a_write_of_a_new_file_only_if_unchanged_is_refused_alone() {
    let time = Some(wire::Modified::default());
    let stamp = wire::Stamp { size: 1, modified: time, inode: 2, changed: time };
    let write =
        ToDaemon::WriteFile(wire::WriteFile { path: "/a".into(), size: 1, unchanged: Some(stamp), create_new: true });
    let frame = wire::ToDaemon { channel: 0, id: 6, message: Some(write) }.encode_to_vec();
    let Request::Refused(Refusal { id: 6, why }) = decode_request(&frame).unwrap() else { panic!("not refused") };
    assert!(why.contains("create_new and unchanged"), "{why}");
}
