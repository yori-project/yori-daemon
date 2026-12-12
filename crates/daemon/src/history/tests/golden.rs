//! A session's history files held to golden bytes, in a file and a typing
//! entries' file each, as a daemon keeps them:
//!
//! - **0.1.1's** (`golden/0.1.1/history/`): format 2's, which its writer
//!   wrote, and format 1's, which it read but never wrote, framed here
//!   from legacy's entries as its reader expects. A starting daemon reads
//!   each and writes it again in this build's format, holding the same.
//!   These stay while a daemon reads 0.1.1's files.
//! - **0.1.2's** (`golden/0.1.2/history/`): an entry of every kind as this
//!   build writes it (until its writer stops being 0.1.2's), read back by
//!   every later release of its file major.
//! - **0.1.4's** (`golden/0.1.4/history/`): an end naming who ended it,
//!   which no sample made from the types' shape says (legacy has no place
//!   for it), written and read back the same.
//!
//! What each is read as is held by its own golden file, its entries'
//! `Debug` (`<file>.txt`), so a later change to Yori's own types can't
//! change what an old file reads as unseen.

use super::*;
use crate::golden::put;
use crate::history::on_disk::{typing_whole, whole_file};
use yori_golden::{GoldenFolder, samples_of_variant, variant_names};
use yori_net::file_format::FileFormat;
use yori_proto::InviteEnd;
use yori_proto::legacy::{self as frozen, history_format_1};

/// The session the files are of, and its name.
const SESSION: u64 = 7;
const NAME: &str = "api";

/// When every entry happened, and when the daemon reading them starts:
/// so a session they say ended hasn't expired.
const AT: u64 = 1_765_000_000_000;

/// History format 2, 0.1.1's.
const FORMAT_2: u32 = 2;

/// A session's history file, and its typing entries' file.
const LOG: &str = "log";
const TYPING_LOG: &str = "typing.log";

#[tokio::test]
async fn reads_a_format_2_history_and_writes_it_again_in_this_builds_format_until_legacy_goes() {
    reads_and_writes_again(&crate::golden::folder(), "history/format-2").await;
}

#[tokio::test]
async fn reads_a_format_1_history_and_writes_it_again_in_this_builds_format_until_legacy_goes() {
    reads_and_writes_again(&crate::golden::folder(), "history/format-1").await;
}

/// Formats 1 and 2 as 0.1.1's file format frames them, from legacy's
/// entries of every kind: the bytes the reading tests above read. 0.1.1
/// wrote format 2 and read format 1 but never wrote it. Compared only:
/// 0.1.1's files are never written again.
#[test]
fn legacy_frames_a_format_1_and_a_format_2_history() {
    let format_1 = (0..variant_names::<history_format_1::Happened>().len()).flat_map(samples_of_variant);
    let format_1 = (1..).zip(format_1).map(|(number, what)| history_format_1::HistoryEntry { number, at: AT, what });
    let (typing, rest): (Vec<_>, Vec<_>) = format_1.partition(|e| {
        matches!(
            e.what,
            history_format_1::Happened::TypedInto { .. } | history_format_1::Happened::TypingDropped { .. }
        )
    });
    legacy_frames("history/format-1", legacy::OLDEST, &rest, &typing);
    let format_2 = (0..variant_names::<frozen::Happened>().len()).flat_map(samples_of_variant);
    let format_2 = (1..).zip(format_2).map(|(number, what)| frozen::HistoryEntry { number, at: AT, what });
    let (typing, rest): (Vec<_>, Vec<_>) = format_2
        .partition(|e| matches!(e.what, frozen::Happened::TypedInto { .. } | frozen::Happened::TypingDropped { .. }));
    legacy_frames("history/format-2", FORMAT_2, &rest, &typing);
}

#[tokio::test]
async fn release_writes_a_history_and_its_typing_entries() {
    let (typing, rest) = every_entry().into_iter().partition::<Vec<HistoryEntry>, _>(is_typing);
    let mut log = SessionLog::new(NAME);
    log.entries = rest.into_iter().map(Stored::new).collect();
    log.typing = typing.into_iter().map(Stored::new).collect();
    let home = Scratch::new();
    let h = History::new(Some(&home.0), Events::new(), quiet(), test_clock(AT).0);
    h.send(Op::Whole { id: SESSION, bytes: whole_file(&log) });
    h.send(Op::Typing { id: SESSION, bytes: typing_whole(&log) });
    written(&h).await;
    let golden = this_release();
    golden.check(&format!("history/{}", file_name(LOG)), &std::fs::read(file(&dir(&home.0), SESSION)).unwrap());
    let typed = std::fs::read(typing_file(&dir(&home.0), SESSION)).unwrap();
    golden.check(&format!("history/{}", file_name(TYPING_LOG)), &typed);
}

#[tokio::test]
async fn release_writes_an_end_naming_who_ended_it() {
    let kai = Person {
        name: "kai".into(),
        fingerprint: Some(yori_proto::Fingerprint([0x4f; 8])),
        you: false,
        this_device: false,
    };
    let socket = Person { name: "studio".into(), fingerprint: None, you: true, this_device: false };
    let ended = |number, by| HistoryEntry {
        number,
        at: AT,
        what: Happened::TerminalEnded { terminal: 1, address: "api/1".into(), code: Some(129), by: Some(by) },
    };
    let mut log = SessionLog::new(NAME);
    log.entries = [Stored::new(ended(1, kai)), Stored::new(ended(2, socket))].into();
    let home = Scratch::new();
    let h = History::new(Some(&home.0), Events::new(), quiet(), test_clock(AT).0);
    h.send(Op::Whole { id: SESSION, bytes: whole_file(&log) });
    written(&h).await;
    let golden = GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.4"));
    let name = format!("history/ended-by-{}", file_name(LOG));
    let path = file(&dir(&home.0), SESSION);
    golden.check(&name, &std::fs::read(&path).unwrap());
    std::fs::write(&path, golden.read(&name)).unwrap();
    let read = read_file(&path).unwrap();
    let sent: Vec<HistoryEntry> = log.entries.iter().filter_map(|e| e.understood().cloned()).collect();
    assert_eq!(understood(&read.entries), sent, "{name}: read back otherwise");
    golden.check(&format!("{name}.txt"), said(&sent).as_bytes());
}

#[test]
fn reads_a_0_1_2_history_and_its_typing_entries_while_its_file_major_lasts() {
    let golden = this_release();
    let home = Scratch::new();
    std::fs::create_dir_all(dir(&home.0)).unwrap();
    for (path, kind) in [(file(&dir(&home.0), SESSION), LOG), (typing_file(&dir(&home.0), SESSION), TYPING_LOG)] {
        let name = format!("history/{}", file_name(kind));
        std::fs::write(&path, golden.read(&name)).unwrap();
        let read = read_file(&path).unwrap();
        assert_eq!((read.name.as_str(), read.torn, read.older), (NAME, false, false), "{name}");
        golden.check(&format!("{name}.txt"), said(&understood(&read.entries)).as_bytes());
    }
}

/// The golden files of this release.
fn this_release() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.2"))
}

/// The files in `golden`'s `folder`, each read as its `Debug` golden
/// file says, then written again in [`FORMAT`] by a starting daemon,
/// holding the same.
async fn reads_and_writes_again(golden: &GoldenFolder, folder: &str) {
    let home = Scratch::new();
    std::fs::create_dir_all(dir(&home.0)).unwrap();
    let (history, typed) = (file(&dir(&home.0), SESSION), typing_file(&dir(&home.0), SESSION));
    let mut read_before = Vec::new();
    for (path, kind) in [(&history, LOG), (&typed, TYPING_LOG)] {
        let name = format!("{folder}/{}", file_name(kind));
        put(&name, path);
        let read = read_file(path).unwrap();
        assert_eq!((read.name.as_str(), read.torn, read.older), (NAME, false, true), "{name}");
        let entries = understood(&read.entries);
        golden.check(&format!("{name}.txt"), said(&entries).as_bytes());
        read_before.push(entries);
    }
    // Its writer thread stopped first: what load writes again is on disk
    // when load returns, before the daemon answers anyone, written by load
    // itself.
    let h = History::new(Some(&home.0), Events::new(), quiet(), test_clock(AT).0);
    h.stop();
    h.load();
    for (path, before) in [&history, &typed].into_iter().zip(read_before) {
        let again = read_file(path).unwrap();
        assert!(!again.older, "{}: written again in format {FORMAT}", path.display());
        assert_eq!(understood(&again.entries), before, "{}: holding the same", path.display());
    }
}

/// `entries` as their `Debug` golden file holds them: one a line.
fn said(entries: &[HistoryEntry]) -> String {
    entries.iter().map(|e| format!("{e:?}\n")).collect()
}

fn file_name(kind: &str) -> String {
    format!("{SESSION:016x}.{kind}")
}

/// The samples of an entry of every kind, then each kind that may leave a
/// value out leaving out all it may, numbered in order, as this build has
/// them.
fn every_entry() -> Vec<HistoryEntry> {
    let happened = (0..variant_names::<Happened>().len()).flat_map(samples_of_variant::<Happened>);
    let happened = happened.chain(leaving_out());
    (1..).zip(happened).map(|(number, what)| HistoryEntry { number, at: AT, what }).collect()
}

/// Each kind of entry that may leave a value out, leaving out all it may:
/// the machine's own socket (no fingerprint), nobody who did it, no exit
/// code, invite, role, caller, conversation or folder.
fn leaving_out() -> Vec<Happened> {
    let socket = || Person { name: "socket".into(), fingerprint: None, you: true, this_device: false };
    let (terminal, address) = (1, String::from("api/1"));
    let lowered = ControlMove { from: None, to: None, how: ControlHow::Lowered { by: None, owner: true } };
    vec![
        Happened::Joined { who: socket(), role: Role::Viewer, invite: None },
        Happened::Role { who: socket(), was: None, now: None, by: None },
        Happened::InviteEnded { invite: 4, how: InviteEnd::Expired, by: None },
        Happened::Control { terminal, address: address.clone(), moved: lowered },
        Happened::TerminalStarted {
            terminal,
            address: address.clone(),
            by: None,
            command: "make".into(),
            conversation: None,
            folder: None,
        },
        Happened::TerminalEnded { terminal, address: address.clone(), code: None, by: None },
        Happened::TerminalRemoved { terminal, address: address.clone(), by: None },
        Happened::TypedInto { terminal, address, by: socket(), from: None, from_address: None, times: 1, last: AT },
    ]
}

/// A history file and a typing entries' file in legacy `format`, holding
/// `entries` and `typing`, are the golden files in `folder`: each the
/// header (the magic, the format, the session's name, its length a
/// big-endian `u16` first), then each entry, its length a big-endian
/// `u32` first.
fn legacy_frames<E: serde::Serialize>(folder: &str, format: u32, entries: &[E], typing: &[E]) {
    for (entries, kind) in [(entries, LOG), (typing, TYPING_LOG)] {
        let mut bytes = FileFormat { writes: format, ..FILE_FORMAT }.frame(&[]);
        bytes.extend(u16::try_from(NAME.len()).unwrap().to_be_bytes());
        bytes.extend(NAME.as_bytes());
        for entry in entries {
            let body = postcard::to_stdvec(entry).unwrap();
            bytes.extend(u32::try_from(body.len()).unwrap().to_be_bytes());
            bytes.extend(body);
        }
        let name = format!("{folder}/{}", file_name(kind));
        assert!(crate::golden::folder().read(&name) == bytes, "{name} differs from what legacy frames");
    }
}
