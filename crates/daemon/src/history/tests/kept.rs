//! A history file a later release of its file major wrote: written again
//! by this build with everything it doesn't understand as it was read, an
//! entry of a kind it doesn't know, or saying what Yori can't hold, kept
//! in its place and never shown, in a typing entries' file too and as the
//! bounds drop entries; one needing a feature this build lacks left alone;
//! and a header past the file major's bounds damage.

use super::*;
use crate::history::body::{self, Entry};
use crate::history::bounds::drop_tenth;
use crate::history::on_disk::{MAX_NAME, Unread};
use crate::history::stored::framed;
use crate::wire::yori::files::m1 as files;
use files::history_entry::{self, happened};
use prost::Message as _;
use std::collections::BTreeSet;

/// An entry a later release wrote, numbered `number` (under 128), of a
/// kind this build doesn't know: field 99 of its `what`.
fn of_a_later_kind(number: u8) -> Vec<u8> {
    vec![0x08, number, 0x10, 6, 0x1a, 3, 0x98, 0x06, 0x01]
}

/// A history file of this build's format: `header`, then `entries`.
fn history_file(header: &[u8], entries: &[&[u8]]) -> Vec<u8> {
    let mut bytes = FILE_FORMAT.frame(&framed(header));
    entries.iter().for_each(|entry| bytes.extend(framed(entry)));
    bytes
}

/// A header of this build's, for a session called `api`.
fn header() -> Vec<u8> {
    body::new_header("api", &BTreeSet::new())
}

/// An entry of this build's, numbered `number`: kai joined.
fn joined(number: u64) -> Vec<u8> {
    let joined = Happened::Joined { who: kai(), role: Role::Editor, invite: None };
    Stored::new(HistoryEntry { number, at: 5, what: joined }).bytes
}

/// A log that keeps what is said in it, and what it keeps.
fn said() -> (Log, Arc<Mutex<Vec<String>>>) {
    let said = Arc::new(Mutex::new(Vec::<String>::new()));
    let kept = said.clone();
    (Log::to(move |m| kept.lock().unwrap().push(m.to_string())), said)
}

/// A scratch home holding session 7's history file, `bytes`.
fn home_with(bytes: &[u8]) -> (Scratch, PathBuf) {
    let home = Scratch::new();
    std::fs::create_dir_all(dir(&home.0)).unwrap();
    let path = file(&dir(&home.0), 7);
    std::fs::write(&path, bytes).unwrap();
    (home, path)
}

#[tokio::test]
async fn a_later_releases_history_is_written_again_with_all_it_had_and_numbered_on() {
    // A header and an entry with a field this build doesn't know (field 3
    // of the header, field 9 of the entry), and an entry of a kind it
    // doesn't know, numbered last.
    let mut header = body::new_header("api", &BTreeSet::new());
    header.extend([0x1a, 2, b'h', b'i']);
    let joined = Happened::Joined { who: kai(), role: Role::Editor, invite: None };
    let mut first = Stored::new(HistoryEntry { number: 1, at: 5, what: joined.clone() }).bytes;
    first.extend([0x48, 0x07]);
    let later = of_a_later_kind(2);
    let kept = history_file(&header, &[&first, &later]);
    // A crash tore the entry after them, so the next daemon writes it whole
    // again as it starts.
    let mut torn = kept.clone();
    torn.extend([0, 0, 0, 40, 1]);
    let (home, path) = home_with(&torn);
    let h = History::new(Some(&home.0), Events::new(), quiet(), test_clock(10).0);
    h.load();
    assert_eq!(std::fs::read(&path).unwrap(), kept, "written again with everything it had, as it was");
    assert_eq!(whats(&h, 7), std::slice::from_ref(&joined), "the entry of a kind it doesn't know isn't shown");
    // The next entry is numbered past it, and goes after it.
    h.people(7, "api", vec![(kai(), Role::Editor), (alice(), Role::Owner)]);
    let page = h.page(7, None, 10).unwrap().0;
    assert_eq!(page.iter().map(|e| e.number).collect::<Vec<_>>(), [1, 3]);
    written(&h).await;
    let next = Stored::new(page[1].clone());
    assert_eq!(std::fs::read(&path).unwrap(), history_file(&header, &[&first, &later, &next.bytes]));
}

#[tokio::test]
async fn an_entry_whose_folder_isnt_utf8_is_written_again_as_it_was_read_and_never_shown() {
    let started = happened::TerminalStarted { folder: Some(b"/home/kai/caf\xe9".to_vec()), ..Default::default() };
    let what = Some(history_entry::Happened { what: Some(happened::What::TerminalStarted(started)) });
    let not_utf8 = files::HistoryEntry { number: 2, at: 6, what }.encode_to_vec();
    let kept = history_file(&header(), &[&joined(1), &not_utf8]);
    let (home, path) = home_with(&kept);
    // Torn after them twice: each daemon that starts writes what it read
    // again, the second what the first wrote.
    for start in ["first", "second"] {
        let mut torn = std::fs::read(&path).unwrap();
        torn.extend([0, 0, 0, 40, 1]);
        std::fs::write(&path, torn).unwrap();
        let h = History::new(Some(&home.0), Events::new(), quiet(), test_clock(10).0);
        h.load();
        assert_eq!(std::fs::read(&path).unwrap(), kept, "{start}: written again as it was read");
        let shown: Vec<u64> = h.page(7, None, 10).unwrap().0.iter().map(|e| e.number).collect();
        assert_eq!(shown, [1], "{start}: the entry it doesn't understand isn't shown");
    }
}

#[tokio::test]
async fn a_history_needing_a_feature_this_build_lacks_is_left_alone_and_said() {
    let mut header = vec![0x0a, 5];
    header.extend(b"inbox");
    header.extend(body::new_header("api", &BTreeSet::new()));
    let joined = Happened::Joined { who: kai(), role: Role::Editor, invite: None };
    let entry = Stored::new(HistoryEntry { number: 1, at: 5, what: joined }).bytes;
    let needing = history_file(&header, &[&entry]);
    let (home, path) = home_with(&needing);
    let (log, said) = said();
    let h = History::new(Some(&home.0), Events::new(), log, test_clock(10).0);
    h.load();
    // The session goes on here, and ends: nothing of it is written.
    h.people(7, "api", vec![(kai(), Role::Editor)]);
    h.session_ended(7);
    written(&h).await;
    assert_eq!(std::fs::read(&path).unwrap(), needing, "never written over");
    let said = said.lock().unwrap().join("\n");
    let left = "session #0000000000000007's history file needs features this release lacks (inbox): left as it is";
    assert!(said.contains(left), "{said}");
}

#[tokio::test]
async fn an_entry_saying_what_yori_cannot_hold_is_kept_unseen_and_said_never_its_file_moved_aside() {
    // A person's fingerprint of 7 bytes: it decodes, but no person has it.
    let who = history_entry::Person { name: "kai".into(), fingerprint: Some(vec![4; 7]), you: false };
    let left = happened::Left { who: Some(who) };
    let what = history_entry::Happened { what: Some(happened::What::Left(left)) };
    let unheld = files::HistoryEntry { number: 2, at: 6, what: Some(what) }.encode_to_vec();
    let bytes = history_file(&header(), &[&joined(1), &unheld]);
    let (home, path) = home_with(&bytes);
    let (log, said) = said();
    let h = History::new(Some(&home.0), Events::new(), log, test_clock(10).0);
    h.load();
    assert_eq!(std::fs::read(&path).unwrap(), bytes, "neither moved aside nor written over");
    assert_eq!(whats(&h, 7).len(), 1, "only the entry it can hold is shown");
    let said = said.lock().unwrap().join("\n");
    let unseen = "entry 2 of session #0000000000000007's history says what this release can't hold (a fingerprint of 7 \
                  bytes): kept as it is, and never shown";
    assert!(said.contains(unseen), "{said}");
    h.people(7, "api", vec![(kai(), Role::Editor), (alice(), Role::Owner)]);
    let numbers: Vec<u64> = h.page(7, None, 10).unwrap().0.iter().map(|e| e.number).collect();
    assert_eq!(numbers, [1, 3], "numbered past it");
}

#[tokio::test]
async fn a_typing_entries_file_keeps_an_entry_it_does_not_understand_and_numbers_past_it() {
    let (home, _) = home_with(&history_file(&header(), &[&joined(1)]));
    let typed_path = typing_file(&dir(&home.0), 7);
    let later = of_a_later_kind(2);
    std::fs::write(&typed_path, history_file(&header(), &[&later])).unwrap();
    let h = History::new(Some(&home.0), Events::new(), quiet(), test_clock(10).0);
    h.load();
    h.record(7, "api", typed(None, kai(), 1));
    written(&h).await;
    let read = read_file(&typed_path).unwrap();
    let numbers: Vec<u64> = read.entries.iter().map(Stored::number).collect();
    assert_eq!(numbers, [2, 3], "kept, and the new one numbered past it");
    assert_eq!(read.entries[0].bytes, later, "as it was read");
    assert_eq!(read.entries[0].entry, Entry::NotUnderstood { number: 2, at: 6 });
}

#[test]
fn the_bounds_drop_entries_this_build_does_not_understand_as_any_other_counting_them() {
    let mut log = SessionLog::new("api");
    for number in 1..=10 {
        let bytes = of_a_later_kind(number);
        let read = body::read_entry(&bytes).unwrap();
        let stored = Stored::read(&bytes, read);
        log.bytes += stored.size();
        log.entries.push_back(stored);
    }
    drop_tenth(&mut log);
    let note = log.entries[0].understood().cloned();
    assert_eq!(note, Some(HistoryEntry { number: 1, at: 6, what: Happened::Dropped { entries: 1 } }));
    let kept: Vec<u64> = log.entries.iter().skip(1).map(Stored::number).collect();
    assert_eq!(kept, (2..=10).collect::<Vec<u64>>());
    assert_eq!(log.bytes, log.entries.iter().map(Stored::size).sum::<usize>(), "what they take, counted");
}

#[test]
fn a_header_naming_its_session_past_256_bytes_or_claiming_past_64_kib_is_damage() {
    let long = body::new_header(&"a".repeat(MAX_NAME + 1), &BTreeSet::new());
    let (_home, path) = home_with(&history_file(&long, &[]));
    let Err(Unread::Damaged(why)) = read_file(&path) else { panic!("a name past {MAX_NAME} bytes read") };
    assert!(why.to_string().contains("name is 257 bytes"), "{why:#}");
    let claiming = FILE_FORMAT.frame(&70_000u32.to_be_bytes());
    let (_home, path) = home_with(&claiming);
    let Err(Unread::Damaged(why)) = read_file(&path) else { panic!("a header past 64 KiB read") };
    assert!(why.to_string().contains("its header claims 70000 bytes"), "{why:#}");
}
