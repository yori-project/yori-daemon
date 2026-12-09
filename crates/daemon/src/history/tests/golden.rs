//! A session's history files as 0.1.1 keeps them, held to golden bytes
//! (`history/`): format 2's, which its writer writes, made from samples
//! of an entry of every kind as legacy has them; and format 1's, which
//! 0.1.1 never writes but reads, made from history format 1's entries and
//! framed as its reader expects, then read and written again in format 2
//! by a starting daemon. Typing entries are in a file of their own, as a
//! daemon keeps them. The writing tests (`release_*`) go once the writer
//! stops being 0.1.1's; the reading ones stay while a daemon reads 0.1.1's
//! files.

use super::*;
use crate::golden::{holds, put};
use crate::history::on_disk::{typing_whole, whole_file};
use yori_golden::{samples_of_variant, variant_names};
use yori_net::file_format::FileFormat;
use yori_proto::legacy::{self, history_format_1};

/// The session the files are of, and its name.
const SESSION: u64 = 7;
const NAME: &str = "api";

/// When every entry happened, and when the daemon reading them starts:
/// so a session they say ended hasn't expired.
const AT: u64 = 1_765_000_000_000;

#[tokio::test]
async fn release_writes_a_history_and_its_typing_entries() {
    let (typing, rest) = entries().into_iter().partition::<Vec<HistoryEntry>, _>(is_typing);
    let mut log = SessionLog::new(NAME);
    log.entries = rest.iter().map(|e| (e.clone(), encode(e).len())).collect();
    log.typing = typing.iter().map(|e| (e.clone(), encode(e).len())).collect();
    let home = Scratch::new();
    let h = History::new(Some(&home.0), Events::new(), quiet(), test_clock(AT).0);
    h.send(Op::Whole { id: SESSION, bytes: whole_file(&log) });
    h.send(Op::Typing { id: SESSION, bytes: typing_whole(&log) });
    written(&h).await;
    holds(&file(&dir(&home.0), SESSION), &format_2_file(LOG));
    holds(&typing_file(&dir(&home.0), SESSION), &format_2_file(TYPING_LOG));
}

#[test]
fn reads_a_history_and_its_typing_entries_until_legacy_goes() {
    let (typing, rest) = entries().into_iter().partition::<Vec<HistoryEntry>, _>(is_typing);
    let home = Scratch::new();
    std::fs::create_dir_all(dir(&home.0)).unwrap();
    let (history, typed) = (file(&dir(&home.0), SESSION), typing_file(&dir(&home.0), SESSION));
    put(&format_2_file(LOG), &history);
    put(&format_2_file(TYPING_LOG), &typed);
    for (path, kept) in [(history, rest), (typed, typing)] {
        let read = read_file(&path).unwrap();
        assert_eq!((read.name.as_str(), read.torn, read.older), (NAME, false, false), "{}", path.display());
        assert_eq!(read.entries, kept, "{}: read otherwise", path.display());
    }
}

/// Format 1 as 0.1.1's file format frames it, which 0.1.1 reads but
/// never writes: the entries framed by hand, the header by its own code.
#[test]
fn release_frames_a_format_1_history() {
    let (typing, rest) = format_1_entries().into_iter().partition::<Vec<_>, _>(is_format_1_typing);
    let golden = crate::golden::folder();
    golden.check(&format_1_file(LOG), &format_1_bytes(&rest));
    golden.check(&format_1_file(TYPING_LOG), &format_1_bytes(&typing));
}

#[tokio::test]
async fn reads_a_format_1_history_and_writes_it_again_in_format_2_until_legacy_goes() {
    let (typing, rest) = format_1_entries().into_iter().partition::<Vec<_>, _>(is_format_1_typing);
    let home = Scratch::new();
    std::fs::create_dir_all(dir(&home.0)).unwrap();
    let (history, typed) = (file(&dir(&home.0), SESSION), typing_file(&dir(&home.0), SESSION));
    put(&format_1_file(LOG), &history);
    put(&format_1_file(TYPING_LOG), &typed);
    let mut read_as_format_1 = Vec::new();
    for (path, kept) in [(&history, rest), (&typed, typing)] {
        let read = read_file(path).unwrap();
        assert_eq!((read.name.as_str(), read.torn, read.older), (NAME, false, true), "{}", path.display());
        // Each start without the conversation and folder format 1 lacks.
        let said = format!("{:?}", read.entries).replace(", conversation: None, folder: None", "");
        assert_eq!(said, format!("{kept:?}"), "{}: read otherwise", path.display());
        read_as_format_1.push(read.entries);
    }
    let h = History::new(Some(&home.0), Events::new(), quiet(), test_clock(AT).0);
    h.load();
    written(&h).await;
    for (path, before) in [&history, &typed].into_iter().zip(read_as_format_1) {
        let again = read_file(path).unwrap();
        assert!(!again.older, "{}: written again in format {FORMAT}", path.display());
        assert_eq!(again.entries, before, "{}: holding the same", path.display());
    }
}

/// A session's history file, and its typing entries' file.
const LOG: &str = "log";
const TYPING_LOG: &str = "typing.log";

fn format_2_file(kind: &str) -> String {
    format!("history/format-2/{SESSION:016x}.{kind}")
}

fn format_1_file(kind: &str) -> String {
    format!("history/format-1/{SESSION:016x}.{kind}")
}

/// The samples of an entry of every kind, numbered in order, as legacy has them, and as
/// this build reads legacy's bytes: field by field the same (their
/// `Debug`).
fn entries() -> Vec<HistoryEntry> {
    let happened = (0..variant_names::<legacy::Happened>().len()).flat_map(samples_of_variant);
    let sampled = (1..).zip(happened).map(|(number, what)| legacy::HistoryEntry { number, at: AT, what });
    sampled.map(|sample| as_release(&sample)).collect()
}

/// `sample` as this build reads legacy's bytes of it.
fn as_release(sample: &legacy::HistoryEntry) -> HistoryEntry {
    let bytes = postcard::to_stdvec(sample).unwrap();
    let read: HistoryEntry = postcard::from_bytes(&bytes).unwrap();
    assert_eq!(format!("{read:?}"), format!("{sample:?}"), "this build reads legacy's entry otherwise");
    read
}

/// The samples of a format 1 entry of every kind, numbered in order.
fn format_1_entries() -> Vec<history_format_1::HistoryEntry> {
    let happened = (0..variant_names::<history_format_1::Happened>().len()).flat_map(samples_of_variant);
    (1..).zip(happened).map(|(number, what)| history_format_1::HistoryEntry { number, at: AT, what }).collect()
}

fn is_format_1_typing(e: &history_format_1::HistoryEntry) -> bool {
    use history_format_1::Happened;
    matches!(e.what, Happened::TypedInto { .. } | Happened::TypingDropped { .. })
}

/// A history file in format 1 holding `entries`: the header (the magic,
/// format 1, the session's name, its length a big-endian `u16` first),
/// then each entry, its length a big-endian `u32` first.
fn format_1_bytes(entries: &[history_format_1::HistoryEntry]) -> Vec<u8> {
    let mut bytes = FileFormat { writes: BEFORE_CONVERSATION, ..FILE_FORMAT }.frame(&[]);
    bytes.extend(u16::try_from(NAME.len()).unwrap().to_be_bytes());
    bytes.extend(NAME.as_bytes());
    for entry in entries {
        let body = postcard::to_stdvec(entry).unwrap();
        bytes.extend(u32::try_from(body.len()).unwrap().to_be_bytes());
        bytes.extend(body);
    }
    bytes
}
