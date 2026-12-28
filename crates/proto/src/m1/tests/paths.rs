//! Paths, working folders, a program's arguments, environment variables,
//! a folder entry's name and a file edit's text: `bytes` on the wire, since
//! none need be UTF-8, said as the UTF-8 bytes of Yori's own text. One that
//! isn't UTF-8 refuses its message alone, naming its field.

use crate::m1::{Refusal, Request, Told, decode_request, decode_told, encode_client};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, ServerMsg};
use prost::Message as _;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

/// A path in Latin-1, as a machine whose file names aren't UTF-8 has it.
const NOT_UTF8: &[u8] = b"/home/kai/caf\xe9";

fn not_utf8() -> Vec<u8> {
    NOT_UTF8.to_vec()
}

fn variable(name: Vec<u8>, value: Vec<u8>) -> wire::exec::Variable {
    wire::exec::Variable { name, value }
}

/// Running `ls` with one variable in its environment.
fn exec_with(variable: wire::exec::Variable) -> wire::Exec {
    wire::Exec { argv: vec!["ls".into()], env: vec![variable], ..Default::default() }
}

/// An edit of `/a` replacing `old` with `new`.
fn edit_with(old: Vec<u8>, new: Vec<u8>) -> wire::EditFile {
    wire::EditFile { path: "/a".into(), edits: vec![wire::Replace { old, new }], unchanged: None }
}

#[test]
fn a_request_whose_path_argument_variable_or_edit_isnt_utf8_is_refused_on_its_id_naming_it() {
    let command = Some(wire::Command { argv: vec!["vim".into(), not_utf8()] });
    let pin = wire::edit_pins::Pin { pin: 1, path: not_utf8(), before: None };
    let requests = [
        (ToDaemon::ReadFile(wire::ReadFile { path: not_utf8(), max_bytes: None }), "the path"),
        (ToDaemon::ListFolder(wire::ListFolder { path: not_utf8() }), "the path"),
        (
            ToDaemon::WriteFile(wire::WriteFile { path: not_utf8(), size: 1, unchanged: None, create_new: false }),
            "the path",
        ),
        (ToDaemon::EditFile(wire::EditFile { path: not_utf8(), edits: Vec::new(), unchanged: None }), "the path"),
        (ToDaemon::Exec(wire::Exec { argv: vec![not_utf8()], ..Default::default() }), "an argument"),
        (ToDaemon::Exec(exec_with(variable(not_utf8(), "1".into()))), "an environment variable's name"),
        (ToDaemon::Exec(exec_with(variable("LANG".into(), not_utf8()))), "an environment variable's value"),
        (ToDaemon::EditFile(edit_with(not_utf8(), "new".into())), "the text an edit replaces"),
        (ToDaemon::EditFile(edit_with("old".into(), not_utf8())), "an edit's new text"),
        (ToDaemon::Put(wire::Put { terminal: "api".into(), name: not_utf8(), size: 1 }), "the file's name"),
        (
            ToDaemon::Start(wire::Start { session: "api".into(), cwd: Some(not_utf8()), ..Default::default() }),
            "the working folder",
        ),
        (ToDaemon::Create(wire::Create { command, ..Default::default() }), "an argument"),
        (
            ToDaemon::Run(wire::Run { command: vec!["make".into()], cwd: Some(not_utf8()), ..Default::default() }),
            "the working folder",
        ),
        (
            ToDaemon::RemoveWorktree(wire::RemoveWorktree { path: not_utf8(), ..Default::default() }),
            "the worktree's path",
        ),
        (ToDaemon::EditPins(wire::EditPins { edit: Some(wire::edit_pins::Edit::Pin(pin)) }), "a pin's path"),
    ];
    for (id, (message, field)) in (1..).zip(requests) {
        let frame = wire::ToDaemon { channel: 0, id, message: Some(message) }.encode_to_vec();
        let Request::Refused(refusal) = decode_request(&frame).unwrap() else { panic!("{field}: not refused") };
        assert_eq!(refusal, Refusal { id, why: format!("{field} isn't UTF-8") });
    }
}

/// A file as the daemon found it, its times within a second.
fn file_info() -> wire::FileInfo {
    let time = Some(wire::Modified::default());
    wire::FileInfo { path: "/a".into(), modified: time, changed: time, ..Default::default() }
}

fn worktree_at(path: Vec<u8>) -> wire::Worktree {
    let head = Some(wire::WorktreeHead { head: Some(wire::worktree_head::Head::Branch("main".into())) });
    wire::Worktree { path, head, ..Default::default() }
}

/// A snapshot of one session with one running terminal, whose folder is
/// `folder`.
fn snapshot_with_folder(folder: Vec<u8>) -> wire::Snapshot {
    let state = Some(wire::TerminalState { state: Some(wire::terminal_state::State::Running(wire::Nothing {})) });
    let terminal = wire::TerminalInfo { id: 1, number: 1, folder: Some(folder), state, ..Default::default() };
    let session = wire::SessionInfo { id: 7, name: "api".into(), terminals: vec![terminal], ..Default::default() };
    wire::Snapshot { sessions: vec![session], ..Default::default() }
}

/// A snapshot of no session, with the machine's pins: one, at `path`.
fn snapshot_with_pin(path: Vec<u8>) -> wire::Snapshot {
    let pin = wire::pins::Pinned { item: Some(wire::pins::pinned::Item::Pin(wire::pins::Pin { id: 1, path })) };
    wire::Snapshot { pins: Some(wire::Pins { pinned: vec![pin], ..Default::default() }), ..Default::default() }
}

/// A new history entry: a terminal started in `folder`.
fn started_in(folder: Vec<u8>) -> wire::HistoryAdded {
    use wire::happened::{TerminalStarted, What};
    let started = TerminalStarted { terminal: 1, address: "api/1".into(), folder: Some(folder), ..Default::default() };
    let what = Some(wire::Happened { what: Some(What::TerminalStarted(started)) });
    wire::HistoryAdded { session: 7, entry: Some(wire::HistoryEntry { number: 1, at: 2, what }) }
}

/// The daemon's status, with one damaged file set aside, its copy at
/// `copy`.
fn status_with_copy(copy: Vec<u8>) -> wire::DaemonStatus {
    let guard = Some(wire::memory_guard::Guard::None("no systemd".into()));
    let limits = Some(wire::Limits { memory: Some(wire::MemoryGuard { guard }), ..Default::default() });
    let set_aside = vec![wire::FileSetAside { kind: "sessions".into(), copy: Some(copy) }];
    wire::DaemonStatus { build: Some(wire::Build::default()), limits, set_aside, ..Default::default() }
}

#[test]
fn an_answer_whose_path_isnt_utf8_cant_be_read_naming_it() {
    let entry = wire::FolderEntry { name: not_utf8(), kind: 1, size: 0, link: false };
    let worktree = wire::Repository { path: not_utf8(), ..Default::default() };
    let in_repository =
        wire::Repository { path: "/r".into(), worktrees: vec![worktree_at(not_utf8())], ..Default::default() };
    let file = wire::FileInfo { path: not_utf8(), ..file_info() };
    let answers = [
        (FromDaemon::Reading(wire::Reading { file: Some(file.clone()) }), "the file's path"),
        (FromDaemon::Edited(wire::Edited { file: Some(file) }), "the file's path"),
        (FromDaemon::Snapshot(snapshot_with_folder(not_utf8())), "the terminal's folder"),
        (FromDaemon::Snapshot(snapshot_with_pin(not_utf8())), "a pin's path"),
        (FromDaemon::HistoryAdded(started_in(not_utf8())), "the folder it started in"),
        (
            FromDaemon::WorktreeList(wire::WorktreeList { repositories: vec![in_repository], ..Default::default() }),
            "the worktree's path",
        ),
        (FromDaemon::Status(status_with_copy(not_utf8())), "the path of the file's copy"),
        (
            FromDaemon::Listing(wire::FolderListing { folder: "/f".into(), entries: vec![entry], cut: false }),
            "a folder entry's name",
        ),
        (FromDaemon::Listing(wire::FolderListing { folder: not_utf8(), ..Default::default() }), "the folder"),
        (
            FromDaemon::Text(wire::ScreenText { folder: Some(not_utf8()), ..Default::default() }),
            "the terminal's folder",
        ),
        (
            FromDaemon::WorktreeList(wire::WorktreeList { repositories: vec![worktree], ..Default::default() }),
            "the repository's path",
        ),
    ];
    for (message, field) in answers {
        let frame = wire::FromDaemon { channel: 0, id: 8, message: Some(message) }.encode_to_vec();
        match decode_told(&frame).unwrap() {
            Told::Unreadable { channel: 0, id: 8, why, .. } => {
                assert!(why.ends_with(&format!("{field} isn't UTF-8")), "{why}")
            }
            other => panic!("{field}: read as {other:?}"),
        }
    }
}

#[test]
fn a_path_and_a_programs_arguments_are_said_as_their_utf8_bytes() {
    let exec = ClientMsg::Exec {
        id: 2,
        argv: vec!["ls".into(), "café".into()],
        cwd: Some("/home/kai".into()),
        env: vec![("LANG".into(), "fr_FR.UTF-8".into())],
        stdin: None,
        timeout: None,
    };
    let frame = encode_client(0, &exec).expect("major 1 carries it");
    let Some(ToDaemon::Exec(said)) = wire::ToDaemon::decode(&frame[..]).unwrap().message else { panic!("not exec") };
    assert_eq!(said.argv, [b"ls".to_vec(), "café".as_bytes().to_vec()]);
    assert_eq!(said.cwd.as_deref(), Some(&b"/home/kai"[..]));
    assert_eq!(decode_request(&frame).unwrap(), Request::Message { channel: 0, msg: exec });

    let listing = ServerMsg::Listing { id: 8, folder: "/home/kai".into(), entries: Vec::new(), cut: false };
    let frame = crate::m1::encode_server(0, &listing).expect("major 1 carries it");
    assert_eq!(decode_told(&frame).unwrap(), Told::Message { channel: 0, msg: listing });
}
