//! A later release of the file major wrote the file: this release reads
//! it, and its rewrite carries what it doesn't understand (fields at every
//! level, and items it can't understand whole), matching items by their
//! key; one that requires a feature this release lacks is left alone. The
//! later release's bytes are made by hand: this release's schema, then
//! fields at numbers it doesn't have.

use super::*;
use crate::wire::yori::files::m1::restart_file::holder_screens::{TerminalScreen, terminal_screen};
use crate::wire::yori::files::m1::restart_file::{Build, HolderScreens};
use crate::wire::yori::files::m1::sessions_file::{SessionRecord as WireSession, session_record::TerminalEntry};
use crate::wire::yori::files::m1::{RestartFile, terminals_file::TerminalRecord as WireRecord};
use prost::Message as _;

/// A field number no schema of this release has.
const LATER_FIELD: u32 = 99;

/// The number of the field each kind's top message keeps its list in.
const RECORDS_FIELD: u32 = 2;

/// `bytes` as the length-delimited field `number`.
fn field(number: u32, bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    prost::encoding::encode_key(number, prost::encoding::WireType::LengthDelimited, &mut out);
    prost::encoding::encode_varint(bytes.len() as u64, &mut out);
    out.extend(bytes);
    out
}

/// A field this release doesn't know, holding `marker`.
fn later(marker: &str) -> Vec<u8> {
    field(LATER_FIELD, marker.as_bytes())
}

/// `message`'s bytes with a later field holding `marker` after them.
fn with_later(message: &impl prost::Message, marker: &str) -> Vec<u8> {
    let mut bytes = message.encode_to_vec();
    bytes.extend(later(marker));
    bytes
}

/// A file of this file major holding `body`.
fn file_of(body: &[u8]) -> Vec<u8> {
    let mut bytes = FILE_MAJOR.to_be_bytes().to_vec();
    bytes.extend(body);
    bytes
}

fn holds(bytes: &[u8], marker: &str) -> bool {
    bytes.windows(marker.len()).any(|w| w == marker.as_bytes())
}

fn token(digit: char) -> String {
    std::iter::repeat_n(digit, 32).collect()
}

fn wire_record(digit: char, terminal: u64) -> WireRecord {
    WireRecord { token: token(digit), instance: 7, terminal, name: format!("api/{terminal}"), ..Default::default() }
}

#[test]
fn a_later_releases_terminals_records_keep_what_this_release_doesnt_know_through_a_rewrite() {
    let home = scratch();
    let mut body = later("top of a later release");
    body.extend(field(RECORDS_FIELD, &with_later(&wire_record('a', 1), "record a of a later release")));
    body.extend(field(RECORDS_FIELD, &with_later(&wire_record('b', 2), "record b of a later release")));
    write_atomic(&terminals_file(&home), &file_of(&body)).unwrap();
    let Loaded::Read { value: (mut terminals, _), mut kept } = load_terminals(&home).unwrap() else {
        panic!("not read")
    };
    let tokens = |t: &Terminals| t.records.iter().map(|r| r.token.clone()).collect::<Vec<_>>();
    assert_eq!(tokens(&terminals), [token('a'), token('b')]);
    // Terminal b ends and terminal c starts.
    terminals.records.retain(|r| r.token == token('a'));
    terminals.records.push(TerminalRecord { token: token('c'), terminal: 3, ..terminals.records[0].clone() });
    save_terminals(&home, &terminals, &mut kept).unwrap();
    let written = std::fs::read(terminals_file(&home)).unwrap();
    assert!(holds(&written, "top of a later release"), "the top's later field written back");
    assert!(holds(&written, "record a of a later release"), "a's later field written back with it");
    assert!(!holds(&written, "record b of a later release"), "b's gone with it");
    let (again, _) = read_value(load_terminals(&home));
    assert_eq!(tokens(&again), [token('a'), token('c')]);
    std::fs::remove_dir_all(&home).unwrap();
}

/// A terminal's entry whose starter is of a kind this release doesn't know:
/// a case of its `oneof` at a number it doesn't have.
fn entry_of_a_later_starter(id: u64) -> Vec<u8> {
    let entry = TerminalEntry { id, number: 2, command: "sh".into(), ..Default::default() };
    let mut bytes = entry.encode_to_vec();
    let starter = field(LATER_FIELD, b"a starter of a later kind");
    bytes.extend(field(9, &starter));
    bytes
}

#[test]
fn a_later_releases_entry_this_release_cant_understand_is_kept_whole_and_never_acted_on() {
    let home = scratch();
    let known = TerminalEntry { id: 1, number: 1, command: "sh".into(), ..Default::default() };
    let mut session = WireSession { id: 42, name: "api".into(), terminals: vec![known] }.encode_to_vec();
    session.extend(field(3, &entry_of_a_later_starter(2)));
    write_atomic(&sessions_file(&home), &file_of(&field(RECORDS_FIELD, &session))).unwrap();
    let Loaded::Read { value: mut file, mut kept, .. } = load_sessions(&home).unwrap() else { panic!("not read") };
    assert_eq!(kept.not_understood(), 1, "said to be of a later release");
    let ids = |f: &SessionsFile| f.sessions.iter().map(|s| (s.id, s.terminals.len())).collect::<Vec<_>>();
    assert_eq!(ids(&file), [(42, 1)], "only the entry it understands is in the value");
    file.sessions.push(SessionRecord { id: 43, name: "web".into(), terminals: Vec::new() });
    save_sessions(&home, &file, &mut kept).unwrap();
    assert!(holds(&std::fs::read(sessions_file(&home)).unwrap(), "a starter of a later kind"), "kept whole");
    let Loaded::Read { value: again, kept, .. } = load_sessions(&home).unwrap() else { panic!("not read") };
    assert_eq!((ids(&again), kept.not_understood()), (vec![(42, 1), (43, 0)], 1));
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_later_releases_screens_keep_their_holders_terminals_apart() {
    let home = scratch();
    let screen = |terminal: u64| TerminalScreen {
        terminal,
        image: Some(terminal_screen::Image { image: Some(terminal_screen::image::Image::Redraw(b"x".to_vec())) }),
        agent: Some(terminal_screen::AgentRecords::default()),
        ..Default::default()
    };
    let mut holder = HolderScreens { instance: 5, terminals: Vec::new() }.encode_to_vec();
    holder.extend(field(2, &with_later(&screen(1), "screen 1 of a later release")));
    holder.extend(field(2, &with_later(&screen(2), "screen 2 of a later release")));
    let mut body = RestartFile { saved_by: Some(Build::default()), ..Default::default() }.encode_to_vec();
    body.extend(field(3, &holder));
    write_atomic(&restart_file(&home), &file_of(&body)).unwrap();
    let Loaded::Read { value: mut restart, mut kept, .. } = load_restart(&home).unwrap() else { panic!("not read") };
    assert_eq!(restart.screens.iter().map(|s| (s.instance, s.terminal)).collect::<Vec<_>>(), [(5, 1), (5, 2)]);
    // Terminal 2's holder answered: only terminal 1's screen is kept.
    restart.screens.retain(|s| s.terminal == 1);
    save_restart(&home, &restart, &mut kept).unwrap();
    let written = std::fs::read(restart_file(&home)).unwrap();
    assert!(holds(&written, "screen 1 of a later release") && !holds(&written, "screen 2 of a later release"));
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_file_that_requires_a_feature_this_release_lacks_is_left_alone() {
    let home = scratch();
    let feature = "from-a-later-release";
    let required = field(1, feature.as_bytes());
    for path in [terminals_file(&home), sessions_file(&home), restart_file(&home)] {
        write_atomic(&path, &file_of(&required)).unwrap();
    }
    for why in [left_alone(load_terminals(&home)), left_alone(load_sessions(&home)), left_alone(load_restart(&home))] {
        assert!(why.contains(feature), "{why}");
    }
    let screens = screens_dir(&home);
    std::fs::create_dir_all(&screens).unwrap();
    write_atomic(&screen_file(&home, 7), &file_of(&required)).unwrap();
    assert_eq!(load_screen(&home, 7), None, "a last screen it can't read isn't shown");
    // A later screen of a newer file major, beside it.
    write_atomic(&screen_file(&home, 8), &newer()).unwrap();
    let left = write_legacy_screens_again(&home);
    let later =
        yori_proto::FileLeftAlone { kind: "screen".into(), why: yori_proto::LeftAlone::NewerMajor(FILE_MAJOR + 1) };
    assert!(
        matches!(&left[..], [ScreenLeft::Newer(path, file)] if *path == screen_file(&home, 8) && *file == later),
        "only the newer major's is said, by its number: {left:?}"
    );
    assert_eq!(std::fs::read(screen_file(&home, 7)).unwrap(), file_of(&required), "never written over");
    assert_eq!(std::fs::read(screen_file(&home, 8)).unwrap(), newer(), "never written over");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_terminals_record_removed_and_added_again_holds_nothing_it_held_before() {
    let home = scratch();
    let body = field(RECORDS_FIELD, &with_later(&wire_record('a', 1), "record a of a later release"));
    write_atomic(&terminals_file(&home), &file_of(&body)).unwrap();
    let Loaded::Read { value: (mut terminals, _), mut kept } = load_terminals(&home).unwrap() else {
        panic!("not read")
    };
    let record = terminals.records.remove(0);
    save_terminals(&home, &terminals, &mut kept).unwrap();
    terminals.records.push(record);
    save_terminals(&home, &terminals, &mut kept).unwrap();
    let written = std::fs::read(terminals_file(&home)).unwrap();
    assert!(!holds(&written, "record a of a later release"), "an item removed is gone");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_session_removed_and_added_again_holds_nothing_it_held_before() {
    let home = scratch();
    let session = WireSession { id: 42, name: "api".into(), terminals: Vec::new() };
    let body = field(RECORDS_FIELD, &with_later(&session, "a session of a later release"));
    write_atomic(&sessions_file(&home), &file_of(&body)).unwrap();
    let Loaded::Read { value: mut file, mut kept, .. } = load_sessions(&home).unwrap() else { panic!("not read") };
    let session = file.sessions.remove(0);
    save_sessions(&home, &file, &mut kept).unwrap();
    file.sessions.push(session);
    save_sessions(&home, &file, &mut kept).unwrap();
    let written = std::fs::read(sessions_file(&home)).unwrap();
    assert!(!holds(&written, "a session of a later release"), "an item removed is gone");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_screen_removed_and_added_again_holds_nothing_it_held_before() {
    let home = scratch();
    let screen = TerminalScreen {
        terminal: 1,
        image: Some(terminal_screen::Image { image: Some(terminal_screen::image::Image::Redraw(b"x".to_vec())) }),
        agent: Some(terminal_screen::AgentRecords::default()),
        ..Default::default()
    };
    let mut holder = HolderScreens { instance: 5, terminals: Vec::new() }.encode_to_vec();
    holder.extend(field(2, &with_later(&screen, "a screen of a later release")));
    let mut body = RestartFile { saved_by: Some(Build::default()), ..Default::default() }.encode_to_vec();
    body.extend(field(3, &holder));
    write_atomic(&restart_file(&home), &file_of(&body)).unwrap();
    let Loaded::Read { value: mut restart, mut kept, .. } = load_restart(&home).unwrap() else { panic!("not read") };
    let screen = restart.screens.remove(0);
    save_restart(&home, &restart, &mut kept).unwrap();
    restart.screens.push(screen);
    save_restart(&home, &restart, &mut kept).unwrap();
    let written = std::fs::read(restart_file(&home)).unwrap();
    assert!(!holds(&written, "a screen of a later release"), "an item removed is gone");
    std::fs::remove_dir_all(&home).unwrap();
}
