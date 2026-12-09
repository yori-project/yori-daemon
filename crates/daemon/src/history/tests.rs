//! The histories' tests: entries recorded and held for reconnects, typing,
//! the bounds, the files on disk and their damage, and loading them back.

use super::on_disk::{FILE_FORMAT, encode, file, read_file, typing_file};
use super::*;
use crate::events::Events;
use crate::log::Log;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use yori_proto::{ControlHow, ControlMove, Fingerprint, Happened, HistoryEntry, Person, Role};

/// A clock the test moves.
fn test_clock(start: u64) -> (Clock, Arc<AtomicU64>) {
    let now = Arc::new(AtomicU64::new(start));
    let read = now.clone();
    (Arc::new(move || read.load(Ordering::SeqCst)), now)
}

/// A private scratch home with its `state/`, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        crate::state::make_dir(&home).unwrap();
        Scratch(home)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn quiet() -> Log {
    Log::to(|_| {})
}

fn kai() -> Person {
    Person { name: "kai".into(), fingerprint: Some(Fingerprint([4; 8])), you: false }
}

fn alice() -> Person {
    Person { name: "laptop".into(), fingerprint: Some(Fingerprint([1; 8])), you: true }
}

fn whats(h: &History, id: u64) -> Vec<Happened> {
    h.page(id, None, 500).unwrap_or_default().0.into_iter().map(|e| e.what).collect()
}

fn moved(from: Option<Person>, to: Option<Person>, how: ControlHow) -> ControlMove {
    ControlMove { from, to, how }
}

/// Every entry recorded by `h` is on disk, synced.
async fn written(h: &History) {
    h.flush().await;
}

#[tokio::test]
async fn every_kind_is_kept_in_order_numbered_and_timed_and_read_back_by_the_next_daemon() {
    let home = Scratch::new();
    let (clock, now) = test_clock(1_000);
    let events = Events::new();
    let h = History::new(Some(&home.0), events.clone(), quiet(), clock.clone());
    h.people(7, "api", vec![(alice(), Role::Owner)]);
    now.store(2_000, Ordering::SeqCst);
    h.record(7, "api", Happened::InviteMade { invite: 9, by: alice(), role: Role::Editor, seconds: 600 });
    h.record(7, "api", Happened::InviteUsed { invite: 9, by: kai(), role: Role::Editor });
    h.people(7, "api", vec![(alice(), Role::Owner), (kai(), Role::Editor)]);
    let handed = moved(Some(alice()), Some(kai()), ControlHow::Handed { by: alice() });
    h.control(7, "api", 70, "api/1", handed.clone());
    let lowered = Happened::Role { who: kai(), was: Some(Role::Editor), now: Some(Role::Viewer), by: Some(alice()) };
    h.record(7, "api", lowered.clone());
    let page = h.page(7, None, 500).unwrap().0;
    let numbers: Vec<u64> = page.iter().map(|e| e.number).collect();
    assert_eq!(numbers, [1, 2, 3, 4, 5]);
    assert_eq!((page[0].at, page[1].at), (1_000, 2_000), "timed by the machine's clock");
    // Let in with a key code and come in: one entry (the owner, 2026-11-12).
    let want = vec![
        Happened::Joined { who: alice(), role: Role::Owner, invite: None },
        Happened::InviteMade { invite: 9, by: alice(), role: Role::Editor, seconds: 600 },
        Happened::Joined { who: kai(), role: Role::Editor, invite: Some(9) },
        Happened::Control { terminal: 70, address: "api/1".into(), moved: handed },
        lowered,
    ];
    assert_eq!(whats(&h, 7), want);
    // Pages: the newest first asked, older ones after.
    let (newest, more) = h.page(7, None, 2).unwrap();
    assert_eq!((newest.iter().map(|e| e.number).collect::<Vec<_>>(), more), (vec![4, 5], true));
    let (older, more) = h.page(7, Some(4), 10).unwrap();
    assert_eq!((older.len(), more), (3, false));
    assert!(h.page(8, None, 10).is_none(), "no history for a session it never had");

    // The next daemon reads the same back.
    written(&h).await;
    let file = file(&dir(&home.0), 7);
    use std::os::unix::fs::PermissionsExt as _;
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(dir(&home.0)).unwrap().permissions().mode() & 0o777, 0o700);
    drop(h);
    let next = History::new(Some(&home.0), Events::new(), quiet(), clock);
    next.load();
    assert_eq!(whats(&next, 7), want);
    assert_eq!(next.known(7), Some(("api".to_string(), false)), "its name is kept with it");
}

#[tokio::test]
async fn a_reconnect_within_a_minute_is_neither_a_leave_nor_a_join_and_a_longer_one_is_both() {
    let (clock, now) = test_clock(0);
    let h = History::new(None, Events::new(), quiet(), clock);
    h.people(7, "api", vec![(kai(), Role::Editor)]);
    // Gone, and back 59 s later: nothing.
    h.people(7, "api", vec![]);
    now.store(59_000, Ordering::SeqCst);
    h.tick();
    h.people(7, "api", vec![(kai(), Role::Editor)]);
    assert_eq!(whats(&h, 7), [Happened::Joined { who: kai(), role: Role::Editor, invite: None }]);
    // Gone for a minute: a leave, at the time he went, then a join.
    h.people(7, "api", vec![]);
    now.store(120_000, Ordering::SeqCst);
    h.tick();
    now.store(130_000, Ordering::SeqCst);
    h.people(7, "api", vec![(kai(), Role::Editor)]);
    let page = h.page(7, None, 10).unwrap().0;
    assert_eq!(page[1].what, Happened::Left { who: kai() });
    assert_eq!(page[1].at, 59_000, "timed when he went");
    assert_eq!(page[2].what, Happened::Joined { who: kai(), role: Role::Editor, invite: None });
    // Several connections of one person are one: another of his comes
    // and goes with nothing recorded.
    h.people(7, "api", vec![(kai(), Role::Editor), (kai(), Role::Editor)]);
    assert_eq!(h.page(7, None, 10).unwrap().0.len(), 3);
}

/// One entry of each kind, as [`BEFORE_CONVERSATION`] knew them.
fn every_kind() -> Vec<Happened> {
    let kai = kai();
    let moved = ControlMove { from: Some(alice()), to: Some(kai.clone()), how: ControlHow::Handed { by: alice() } };
    let started = Happened::TerminalStarted {
        terminal: 7,
        address: "a/1".into(),
        by: None,
        command: "sh".into(),
        conversation: None,
        folder: None,
    };
    vec![
        Happened::Joined { who: kai.clone(), role: Role::Editor, invite: Some(9) },
        Happened::Left { who: kai.clone() },
        Happened::Role { who: kai.clone(), was: Some(Role::Editor), now: None, by: Some(alice()) },
        Happened::InviteMade { invite: 9, by: alice(), role: Role::Viewer, seconds: 600 },
        Happened::InviteUsed { invite: 9, by: kai.clone(), role: Role::Viewer },
        Happened::InviteEnded { invite: 9, how: yori_proto::InviteEnd::Revoked, by: None },
        Happened::Control { terminal: 7, address: "a/1".into(), moved },
        started,
        Happened::TerminalEnded { terminal: 7, address: "a/1".into(), code: Some(1) },
        Happened::TerminalLost { terminal: 7, address: "a/1".into() },
        Happened::TerminalRemoved { terminal: 7, address: "a/1".into(), by: None },
        Happened::TerminalKept { terminal: 7, address: "a/1".into(), keep: true, by: kai },
        Happened::Dropped { entries: 3 },
        Happened::SessionEnded,
    ]
}

/// The file holds entries in the protocol's own types: a change to
/// any of them changes these bytes, and must come with a new
/// [`FORMAT`] (and a reading of the old one), never move files aside.
#[test]
fn the_files_entries_are_these_bytes_until_the_format_changes() {
    let conversation = Some(yori_proto::Conversation { program: "a".into(), id: "c".into() });
    let resumable = Happened::TerminalStarted {
        terminal: 7,
        address: "a/1".into(),
        by: None,
        command: "sh".into(),
        conversation,
        folder: Some("/w".into()),
    };
    let hex: String = every_kind()
        .into_iter()
        .chain([resumable])
        .map(|what| encode(&HistoryEntry { number: 1, at: 2, what }))
        .map(|b| b.iter().map(|x| format!("{x:02x}")).collect::<String>())
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(hex, GOLDEN, "the history file's entries changed: give them a new FORMAT");
}

/// A history written before a terminal's start had its
/// conversation and folder is read whole, each start without them, and
/// marked to be written again in this build's format.
#[test]
fn a_file_of_the_format_before_is_read_and_written_again() {
    let home = Scratch::new();
    let mut bytes = yori_net::file_format::FileFormat { writes: BEFORE_CONVERSATION, ..FILE_FORMAT }.frame(&[]);
    bytes.extend([0, 3, b'a', b'p', b'i']);
    for (number, entry) in (1..).zip(GOLDEN_BEFORE_CONVERSATION.split(' ')) {
        let hex = |i| u8::from_str_radix(&entry[i..i + 2], 16).unwrap();
        let mut entry: Vec<u8> = (0..entry.len()).step_by(2).map(hex).collect();
        // Numbered in order, as a file's entries are: each golden one is
        // number 1, its first byte after its length.
        entry[4] = number;
        bytes.extend(entry);
    }
    let path = home.0.join("old.log");
    std::fs::write(&path, bytes).unwrap();
    let read = read_file(&path).unwrap();
    let entries: Vec<Happened> = read.entries.into_iter().map(|e| e.what).collect();
    assert_eq!((read.name.as_str(), entries, read.torn, read.older), ("api", every_kind(), false, true));
}

/// Each kind above as this format writes it, one entry each, space
/// apart, then a start with its conversation ("a", "c") and folder
/// ("/w").
const GOLDEN: &str = "00000014010200036b616901040404040404040400010109 00000011010201036b616901040404040404040400 00000026010202036b61690104040404040404040001010001066c6170746f7001010101010101010101 0000001801020309066c6170746f700101010101010101010100d804 0000001301020409036b61690104040404040404040000 00000006010205090200 0000003b0102060703612f3101066c6170746f700101010101010101010101036b61690104040404040404040001066c6170746f7001010101010101010101 0000000e0102070703612f31000273680000 0000000a0102080703612f310101 000000080102090703612f31 0000000901020a0703612f3100 0000001701020b0703612f3101036b616901040404040404040400 0000000401020c03 0000000301020d 000000150102070703612f3100027368010161016301022f77";

/// Each kind of [`every_kind`] as [`BEFORE_CONVERSATION`] wrote it.
const GOLDEN_BEFORE_CONVERSATION: &str = "00000014010200036b616901040404040404040400010109 00000011010201036b616901040404040404040400 00000026010202036b61690104040404040404040001010001066c6170746f7001010101010101010101 0000001801020309066c6170746f700101010101010101010100d804 0000001301020409036b61690104040404040404040000 00000006010205090200 0000003b0102060703612f3101066c6170746f700101010101010101010101036b61690104040404040404040001066c6170746f7001010101010101010101 0000000c0102070703612f3100027368 0000000a0102080703612f310101 000000080102090703612f31 0000000901020a0703612f3100 0000001701020b0703612f3101036b616901040404040404040400 0000000401020c03 0000000301020d";

#[tokio::test]
async fn past_64_mib_a_live_history_keeps_its_newest_entry_and_its_numbers() {
    let (clock, _) = test_clock(0);
    let h = History::new(None, Events::new(), quiet(), clock);
    let command = "x".repeat(MAX_COMMAND);
    let started = |n| Happened::TerminalStarted {
        terminal: n,
        address: "s/1".into(),
        by: None,
        command: command.clone(),
        conversation: None,
        folder: None,
    };
    // Live sessions only, together past the machine's bound.
    for id in 1..=40u64 {
        h.people(id, "s", vec![]);
        for n in 0..1700 {
            h.record(id, "s", started(n));
        }
    }
    let inner = h.inner.lock().unwrap();
    assert!(inner.total <= MACHINE_BYTES, "{}", inner.total);
    assert_eq!(inner.sessions.len(), 40, "no live history goes whole");
    assert!(inner.sessions.values().all(|s| s.next == 1701), "numbers go on");
}

#[test]
fn a_file_moved_aside_is_deleted_once_kept_as_long_as_an_ended_history() {
    let home = Scratch::new();
    std::fs::create_dir_all(dir(&home.0)).unwrap();
    let (old, new) = (dir(&home.0).join("07.log.corrupt-1"), dir(&home.0).join("08.log.corrupt-2"));
    for f in [&old, &new] {
        std::fs::write(f, b"x").unwrap();
    }
    let month_ago = std::time::SystemTime::now() - Duration::from_millis(KEPT_FOR + 1000);
    std::fs::File::options().write(true).open(&old).unwrap().set_modified(month_ago).unwrap();
    let (clock, _) = test_clock(wall_clock()());
    History::new(Some(&home.0), Events::new(), quiet(), clock).load();
    assert!(!old.exists() && new.exists());
}

#[tokio::test]
async fn an_invite_used_by_someone_who_doesnt_come_in_within_a_minute_is_recorded_on_its_own() {
    let (clock, now) = test_clock(0);
    let h = History::new(None, Events::new(), quiet(), clock);
    h.people(7, "api", vec![]);
    h.record(7, "api", Happened::InviteUsed { invite: 9, by: kai(), role: Role::Viewer });
    assert!(whats(&h, 7).is_empty(), "held for their coming in");
    now.store(RECONNECT, Ordering::SeqCst);
    h.tick();
    let page = h.page(7, None, 10).unwrap().0;
    assert_eq!(page[0].what, Happened::InviteUsed { invite: 9, by: kai(), role: Role::Viewer });
    assert_eq!(page[0].at, 0, "timed when it was used");
    // Coming in after that is a join of its own.
    h.people(7, "api", vec![(kai(), Role::Viewer)]);
    assert_eq!(whats(&h, 7)[1], Happened::Joined { who: kai(), role: Role::Viewer, invite: None });
    // A handover records a use still held, rather than lose it.
    h.record(7, "api", Happened::InviteUsed { invite: 10, by: alice(), role: Role::Editor });
    h.seal().await;
    assert!(matches!(whats(&h, 7)[2], Happened::InviteUsed { invite: 10, .. }));
}

#[tokio::test]
async fn driving_that_comes_back_to_the_same_person_within_a_minute_is_not_recorded() {
    let (clock, now) = test_clock(0);
    let h = History::new(None, Events::new(), quiet(), clock);
    h.control(7, "api", 70, "api/1", moved(None, Some(kai()), ControlHow::Attached));
    h.control(7, "api", 70, "api/1", moved(Some(kai()), None, ControlHow::DriverLeft));
    h.control(7, "api", 70, "api/1", moved(None, Some(kai()), ControlHow::Attached));
    assert_eq!(h.page(7, None, 10).unwrap().0.len(), 1, "his window came back: nothing");
    // Someone else drives first: the driver leaving is recorded first,
    // at its time.
    h.control(7, "api", 70, "api/1", moved(Some(kai()), None, ControlHow::DriverLeft));
    now.store(5_000, Ordering::SeqCst);
    h.control(7, "api", 70, "api/1", moved(None, Some(alice()), ControlHow::FirstKey));
    let page = h.page(7, None, 10).unwrap().0;
    assert_eq!(page.len(), 3);
    assert!(matches!(&page[1].what, Happened::Control { moved, .. } if moved.how == ControlHow::DriverLeft));
    assert_eq!(page[1].at, 0);
    assert!(matches!(&page[2].what, Happened::Control { moved, .. } if moved.how == ControlHow::FirstKey));
    // Nobody back for a minute: recorded then.
    h.control(7, "api", 70, "api/1", moved(Some(alice()), None, ControlHow::DriverLeft));
    now.store(65_001, Ordering::SeqCst);
    h.tick();
    assert_eq!(h.page(7, None, 10).unwrap().0.len(), 4);
}

#[tokio::test]
async fn a_session_ending_records_what_was_held_and_who_was_in_it_then_keeps_it_30_days() {
    let home = Scratch::new();
    let (clock, now) = test_clock(10);
    let h = History::new(Some(&home.0), Events::new(), quiet(), clock.clone());
    h.people(7, "api", vec![(kai(), Role::Editor), (alice(), Role::Owner)]);
    h.people(7, "api", vec![(alice(), Role::Owner)]);
    now.store(20, Ordering::SeqCst);
    h.session_ended(7);
    let whats = whats(&h, 7);
    assert_eq!(whats[2], Happened::Left { who: kai() });
    assert_eq!(whats[3], Happened::Left { who: alice() });
    assert_eq!(whats[4], Happened::SessionEnded);
    h.record(7, "api", Happened::InviteEnded { invite: 1, how: yori_proto::InviteEnd::SessionEnded, by: None });
    assert_eq!(h.page(7, None, 10).unwrap().0.len(), 5, "nothing after its end");
    let ended = h.ended();
    assert_eq!(ended.len(), 1);
    assert_eq!((ended[0].id, ended[0].name.as_str(), ended[0].ended, ended[0].entries), (7, "api", 20, 5));
    // Kept 30 days, across a restart too, then deleted.
    written(&h).await;
    drop(h);
    now.store(20 + KEPT_FOR - 1, Ordering::SeqCst);
    let next = History::new(Some(&home.0), Events::new(), quiet(), clock.clone());
    next.load();
    assert_eq!(next.ended().len(), 1);
    assert_eq!(next.known(7), Some(("api".to_string(), true)));
    now.store(20 + KEPT_FOR, Ordering::SeqCst);
    next.tick();
    assert!(next.ended().is_empty() && next.page(7, None, 1).is_none());
    written(&next).await;
    assert!(!file(&dir(&home.0), 7).exists(), "its file is deleted");
    drop(next);
    // A daemon that starts after the 30 days deletes it too.
    let h = History::new(Some(&home.0), Events::new(), quiet(), clock);
    h.people(8, "web", vec![]);
    h.session_ended(8);
    written(&h).await;
    drop(h);
    now.store(20 + 2 * KEPT_FOR + 1, Ordering::SeqCst);
    let (clock, _) = test_clock(20 + 2 * KEPT_FOR + 1);
    let later = History::new(Some(&home.0), Events::new(), quiet(), clock);
    later.load();
    assert!(later.ended().is_empty());
}

#[tokio::test]
async fn past_10000_entries_the_oldest_tenth_goes_and_the_first_left_says_so() {
    let home = Scratch::new();
    let (clock, _) = test_clock(0);
    let h = History::new(Some(&home.0), Events::new(), quiet(), clock.clone());
    h.people(7, "api", vec![]);
    for n in 0..MAX_ENTRIES as u64 {
        h.record(7, "api", Happened::InviteEnded { invite: n, how: yori_proto::InviteEnd::Expired, by: None });
    }
    assert_eq!(h.page(7, None, 1).unwrap().0[0].number, MAX_ENTRIES as u64);
    assert!(!h.page(7, None, MAX_ENTRIES).unwrap().1, "all 10,000 kept");
    h.record(7, "api", Happened::InviteEnded { invite: 0, how: yori_proto::InviteEnd::Expired, by: None });
    let (all, more) = h.page(7, None, MAX_ENTRIES + 1).unwrap();
    assert!(!more);
    assert_eq!(all[0].what, Happened::Dropped { entries: 1000 });
    assert_eq!(all[0].number, 1000, "it takes the last dropped one's number");
    assert_eq!(all[1].number, 1001);
    assert_eq!(all.len(), MAX_ENTRIES + 1 - 1000 + 1);
    // On disk the same, for the next daemon.
    written(&h).await;
    drop(h);
    let next = History::new(Some(&home.0), Events::new(), quiet(), clock);
    next.load();
    let read = next.page(7, None, MAX_ENTRIES).unwrap().0;
    assert_eq!(read, all);
    // A second drop counts both.
    for n in 0..1000 {
        next.record(7, "api", Happened::InviteEnded { invite: n, how: yori_proto::InviteEnd::Expired, by: None });
    }
    let first = next.page(7, None, MAX_ENTRIES).unwrap().0.remove(0);
    assert!(matches!(first.what, Happened::Dropped { entries } if entries > 1000), "{first:?}");
}

#[tokio::test]
async fn past_2_mib_the_oldest_tenth_goes_too() {
    let (clock, _) = test_clock(0);
    let h = History::new(None, Events::new(), quiet(), clock);
    h.people(7, "api", vec![]);
    let command = "x".repeat(MAX_COMMAND * 4);
    // A folder longer than any folder can be isn't kept.
    let conversation = Some(yori_proto::Conversation { program: "a".into(), id: "c".into() });
    let folder = Some("/".repeat(MAX_FOLDER + 1));
    for n in 0..3000 {
        let what = Happened::TerminalStarted {
            terminal: n,
            address: "api/1".into(),
            by: None,
            command: command.clone(),
            conversation: conversation.clone(),
            folder: folder.clone(),
        };
        h.record(7, "api", what);
    }
    let all = h.page(7, None, MAX_ENTRIES).unwrap().0;
    assert!(matches!(all[0].what, Happened::Dropped { .. }), "{:?}", all[0].what);
    let bytes: usize = all.iter().map(|e| encode(e).len()).sum();
    assert!(bytes <= MAX_BYTES, "{bytes}");
    let Happened::TerminalStarted { command, folder, .. } = &all[1].what else { panic!() };
    assert_eq!(command.len(), MAX_COMMAND, "a command is cut");
    assert_eq!(folder, &None, "a folder too long to be one isn't kept");
}

#[tokio::test]
async fn past_64_mib_for_the_machine_the_history_that_ended_longest_ago_loses_entries_first() {
    let (clock, now) = test_clock(0);
    let h = History::new(None, Events::new(), quiet(), clock);
    let command = "x".repeat(MAX_COMMAND);
    let fill = |id: u64, n: usize| {
        h.people(id, "s", vec![]);
        for i in 0..n {
            let what = Happened::TerminalStarted {
                terminal: i as u64,
                address: "s/1".into(),
                by: None,
                command: command.clone(),
                conversation: None,
                folder: None,
            };
            h.record(id, "s", what);
        }
    };
    // 40 sessions of ~1.8 MiB each: over 64 MiB together.
    for id in 1..=40 {
        fill(id, 1700);
        now.fetch_add(1, Ordering::SeqCst);
        if id <= 10 {
            h.session_ended(id);
        }
    }
    let inner = h.inner.lock().unwrap();
    assert!(inner.total <= MACHINE_BYTES, "{}", inner.total);
    // The first to end lost entries; the live ones kept all theirs.
    let first = &inner.sessions.get(&1).map(|s| s.entries.len());
    assert!(first.is_none_or(|n| n < 1702), "{first:?}");
    assert_eq!(inner.sessions[&40].entries.len(), 1700);
}

#[tokio::test]
async fn a_torn_last_entry_is_cut_off_and_a_file_that_cant_be_read_is_moved_aside() {
    let home = Scratch::new();
    let (clock, _) = test_clock(0);
    let h = History::new(Some(&home.0), Events::new(), quiet(), clock.clone());
    h.people(7, "api", vec![(kai(), Role::Editor)]);
    h.people(8, "web", vec![(kai(), Role::Editor)]);
    written(&h).await;
    drop(h);
    // A crash in the middle of writing 7's next entry.
    let seven = file(&dir(&home.0), 7);
    let mut f = std::fs::OpenOptions::new().append(true).open(&seven).unwrap();
    f.write_all(&[0, 0, 0, 40, 1, 2]).unwrap();
    drop(f);
    // 8's is damaged.
    let eight = file(&dir(&home.0), 8);
    std::fs::write(&eight, b"yorihist\0\0\0\x01\0\x03web\0\0\0\x03\xff\xff\xff").unwrap();
    let said = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = {
        let said = said.clone();
        Log::to(move |m| said.lock().unwrap().push(m.to_string()))
    };
    let next = History::new(Some(&home.0), Events::new(), log, clock);
    next.load();
    assert_eq!(
        whats(&next, 7),
        [Happened::Joined { who: kai(), role: Role::Editor, invite: None }],
        "cut where it tore"
    );
    assert!(next.page(8, None, 10).is_none(), "a new history in its place");
    let aside: Vec<String> = std::fs::read_dir(dir(&home.0))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(&format!("{:016x}.log.corrupt-", 8)))
        .collect();
    assert_eq!(aside.len(), 1, "moved aside");
    let said = said.lock().unwrap().join("\n");
    assert!(said.contains("couldn't be read") && said.contains("moved aside"), "{said}");
    // 7's file was written whole again, without the torn bytes.
    written(&next).await;
    let read = read_file(&seven).unwrap();
    assert_eq!((read.name.as_str(), read.entries, read.torn), ("api", next.page(7, None, 10).unwrap().0, false));
    // And 8's starts again from 1.
    next.people(8, "web", vec![(alice(), Role::Owner)]);
    assert_eq!(next.page(8, None, 10).unwrap().0[0].number, 1);
}

#[tokio::test]
async fn a_daemon_that_starts_again_holds_who_was_in_and_who_drove_for_a_minute() {
    let home = Scratch::new();
    let (clock, now) = test_clock(0);
    let h = History::new(Some(&home.0), Events::new(), quiet(), clock.clone());
    h.people(7, "api", vec![(kai(), Role::Editor), (alice(), Role::Owner)]);
    h.control(7, "api", 70, "api/1", moved(None, Some(kai()), ControlHow::Attached));
    written(&h).await;
    drop(h);
    now.store(500_000, Ordering::SeqCst);
    let next = History::new(Some(&home.0), Events::new(), quiet(), clock);
    next.load();
    // Kai comes back and drives: nothing. Alice doesn't come back.
    next.people(7, "api", vec![(kai(), Role::Editor)]);
    next.control(7, "api", 70, "api/1", moved(None, Some(kai()), ControlHow::Attached));
    assert_eq!(next.page(7, None, 10).unwrap().0.len(), 3);
    now.store(500_000 + RECONNECT, Ordering::SeqCst);
    next.tick();
    let page = next.page(7, None, 10).unwrap().0;
    assert_eq!(page.len(), 4);
    assert_eq!((&page[3].what, page[3].at), (&Happened::Left { who: alice() }, 500_000));
    // A session that didn't come back ended while no daemon ran.
    next.settle(&std::collections::BTreeSet::new());
    assert_eq!(next.ended().len(), 1);
}

#[test]
fn each_new_entry_is_told_to_the_events_owners() {
    let events = Events::new();
    let (clock, _) = test_clock(0);
    let h = History::new(None, events.clone(), quiet(), clock);
    let (wake, _) = events.subscribe(1, crate::Grant::Machine, None, None);
    h.people(7, "api", vec![(kai(), Role::Editor)]);
    let sent = match events.next(1, &wake) {
        crate::events::Next::History(sent) => sent,
        other => panic!("{other:?}"),
    };
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].0, &sent[0].1.what), (7, &Happened::Joined { who: kai(), role: Role::Editor, invite: None }));
}

fn typed(from: Option<u64>, by: Person, terminal: u64) -> Happened {
    Happened::TypedInto {
        terminal,
        address: format!("api/{terminal}"),
        by,
        from,
        from_address: from.map(|f| format!("api/{f}")),
        times: 1,
        last: 0,
    }
}

fn is_typing(e: &HistoryEntry) -> bool {
    matches!(e.what, Happened::TypedInto { .. } | Happened::TypingDropped { .. })
}

/// Session `id`'s typing entries: each one's number, the terminal typed
/// into, how many times, and when the last was.
fn typing(h: &History, id: u64) -> Vec<(u64, u64, u64, u64)> {
    let all = h.page(id, None, usize::MAX).unwrap_or_default().0;
    all.into_iter()
        .filter_map(|e| match e.what {
            Happened::TypedInto { terminal, times, last, .. } => Some((e.number, terminal, times, last)),
            _ => None,
        })
        .collect()
}

/// What `h`'s session histories take, as it counts them, and as their
/// entries do.
fn totals(h: &History) -> (usize, usize) {
    let inner = h.inner.lock().unwrap();
    let entries = inner.sessions.values().flat_map(|s| s.entries.iter().chain(&s.typing));
    (inner.total, entries.map(|(e, _)| encode(e).len()).sum())
}

#[tokio::test]
async fn a_burst_of_sends_is_one_entry_per_caller_terminal_and_minute_counted_and_told_as_it_grows() {
    let events = Events::new();
    let (clock, now) = test_clock(1_000);
    let h = History::new(None, events.clone(), quiet(), clock);
    let (wake, _) = events.subscribe(1, crate::Grant::Machine, None, None);
    h.people(7, "api", vec![(kai(), Role::Editor)]);
    for i in 0..12 {
        now.store(1_000 + i * 4_000, Ordering::SeqCst);
        h.record(7, "api", typed(Some(1), kai(), 2));
    }
    // Into another terminal, from another, by another person (or from
    // none): each its own.
    h.record(7, "api", typed(Some(1), kai(), 3));
    h.record(7, "api", typed(Some(4), kai(), 2));
    h.record(7, "api", typed(Some(1), alice(), 2));
    h.record(7, "api", typed(None, alice(), 2));
    // A minute after its first: a new entry, the next counted on it.
    now.store(61_000, Ordering::SeqCst);
    h.record(7, "api", typed(Some(1), kai(), 2));
    now.store(62_000, Ordering::SeqCst);
    h.record(7, "api", typed(Some(1), kai(), 2));
    let want = [
        (2, 2, 12, 45_000),
        (3, 3, 1, 45_000),
        (4, 2, 1, 45_000),
        (5, 2, 1, 45_000),
        (6, 2, 1, 45_000),
        (7, 2, 2, 62_000),
    ];
    assert_eq!(typing(&h, 7), want);
    assert_eq!(h.page(7, None, 10).unwrap().0[1].at, 1_000, "timed by its first");
    assert_eq!(totals(&h).0, totals(&h).1, "what a count takes is counted");
    // Told once each, as it is when sent: a count grown before it went
    // replaces the one waiting.
    let told = |sent: Vec<(u64, HistoryEntry)>| -> Vec<(u64, Option<u64>)> {
        sent.into_iter()
            .map(|(_, e)| match e.what {
                Happened::TypedInto { times, .. } => (e.number, Some(times)),
                _ => (e.number, None),
            })
            .collect()
    };
    let next = |wake| match events.next(1, wake) {
        crate::events::Next::History(sent) => sent,
        other => panic!("{other:?}"),
    };
    let want = [(1, None), (2, Some(12)), (3, Some(1)), (4, Some(1)), (5, Some(1)), (6, Some(1)), (7, Some(2))];
    assert_eq!(told(next(&wake)), want);
    // Once sent, a count grown is told again, with its number.
    h.record(7, "api", typed(Some(1), kai(), 2));
    assert_eq!(told(next(&wake)), [(7, Some(3))]);
}

#[tokio::test]
async fn ten_thousand_sends_keep_their_newest_500_and_never_displace_another_entry() {
    let (clock, now) = test_clock(0);
    let h = History::new(None, Events::new(), quiet(), clock);
    h.people(7, "api", vec![(alice(), Role::Owner)]);
    h.record(7, "api", Happened::InviteMade { invite: 9, by: alice(), role: Role::Editor, seconds: 600 });
    h.record(7, "api", Happened::InviteUsed { invite: 9, by: kai(), role: Role::Editor });
    h.people(7, "api", vec![(alice(), Role::Owner), (kai(), Role::Editor)]);
    h.record(7, "api", Happened::Role { who: kai(), was: Some(Role::Editor), now: Some(Role::Viewer), by: None });
    let others = h.page(7, None, usize::MAX).unwrap().0;
    assert_eq!(others.len(), 4);
    // Each in a minute of its own: 10,000 entries.
    for n in 0..10_000 {
        now.store(n * TYPING_MINUTE, Ordering::SeqCst);
        h.record(7, "api", typed(Some(1), kai(), 2));
    }
    let all = h.page(7, None, usize::MAX).unwrap().0;
    let (typing, rest): (Vec<HistoryEntry>, Vec<HistoryEntry>) = all.into_iter().partition(is_typing);
    assert_eq!(rest, others, "every join, role and invite kept, and no note of any dropped");
    assert_eq!(typing.len(), MAX_TYPING + 1);
    // The oldest 9,500 went: the first left says so, where the newest
    // of them was (entry 4 + 9,500).
    assert_eq!(typing[0].what, Happened::TypingDropped { entries: 9_500 });
    assert_eq!(typing[0].number, 9_504);
    assert_eq!(typing[1].number, 9_505);
    assert_eq!(typing.last().unwrap().number, 10_004);
    let (counted, sum) = totals(&h);
    assert_eq!(counted, sum);
    let inner = h.inner.lock().unwrap();
    let log = &inner.sessions[&7];
    assert_eq!(log.bytes, others.iter().map(|e| encode(e).len()).sum::<usize>(), "not the session's bound");
}

#[tokio::test]
async fn typing_counts_are_kept_through_a_restart_and_a_crash_loses_only_an_open_minutes_count() {
    let home = Scratch::new();
    let (clock, now) = test_clock(1_000);
    let load = || {
        let h = History::new(Some(&home.0), Events::new(), quiet(), clock.clone());
        h.load();
        h
    };
    let h = load();
    h.people(7, "api", vec![(kai(), Role::Editor)]);
    for _ in 0..5 {
        h.record(7, "api", typed(Some(1), kai(), 2));
    }
    // Its minute over: the next is a new entry, and the one before it
    // is written finished.
    now.store(70_000, Ordering::SeqCst);
    for _ in 0..3 {
        h.record(7, "api", typed(Some(1), kai(), 2));
    }
    assert_eq!(typing(&h, 7), [(2, 2, 5, 1_000), (3, 2, 3, 70_000)]);
    written(&h).await;
    use std::os::unix::fs::PermissionsExt as _;
    let file = typing_file(&dir(&home.0), 7);
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    // A crash: the next daemon has every entry, and the count of each
    // but the minute still open.
    drop(h);
    let h = load();
    assert_eq!(typing(&h, 7), [(2, 2, 5, 1_000), (3, 2, 1, 70_000)]);
    // Nothing is open across a start: the next send is a new entry,
    // numbered on.
    h.record(7, "api", typed(Some(1), kai(), 2));
    h.record(7, "api", typed(Some(1), kai(), 2));
    h.record(7, "api", typed(Some(1), kai(), 2));
    // Stopping writes the counts.
    h.stop();
    drop(h);
    let h = load();
    assert_eq!(typing(&h, 7), [(2, 2, 5, 1_000), (3, 2, 1, 70_000), (4, 2, 3, 70_000)]);
    // So does a handover.
    h.record(7, "api", typed(Some(1), kai(), 2));
    h.record(7, "api", typed(Some(1), kai(), 2));
    h.seal().await;
    drop(h);
    let h = load();
    assert_eq!(typing(&h, 7).last(), Some(&(5, 2, 2, 70_000)));
    // Past 500, the oldest go and the first left says how many: the
    // same read back.
    for n in 0..600 {
        now.store(1_000_000 + n * TYPING_MINUTE, Ordering::SeqCst);
        h.record(7, "api", typed(Some(1), kai(), 2));
    }
    let kept = h.page(7, None, usize::MAX).unwrap().0;
    let notes: Vec<&Happened> = kept.iter().filter(|e| is_note(e)).map(|e| &e.what).collect();
    assert_eq!(notes, [&Happened::TypingDropped { entries: 104 }]);
    assert_eq!(kept.iter().filter(|e| matches!(e.what, Happened::TypedInto { .. })).count(), MAX_TYPING);
    written(&h).await;
    drop(h);
    let h = load();
    assert_eq!(h.page(7, None, usize::MAX).unwrap().0, kept);
    let read: Vec<HistoryEntry> = read_all(&home.0).remove(0).2;
    assert_eq!(read, kept, "read_all reads the typing entries in their places");
    // A session removed and deleted takes its typing entries with it.
    h.session_ended(7);
    now.fetch_add(KEPT_FOR, Ordering::SeqCst);
    h.tick();
    written(&h).await;
    assert!(!file.exists() && !super::on_disk::file(&dir(&home.0), 7).exists());
}

#[tokio::test]
async fn past_64_mib_for_the_machine_typing_entries_go_first() {
    let (clock, now) = test_clock(0);
    let h = History::new(None, Events::new(), quiet(), clock);
    let command = "x".repeat(MAX_COMMAND);
    let far = "y".repeat(2000);
    // 30 sessions of ~1.7 MiB of entries (~51 MiB together, within the
    // machine's bound) and 500 typing entries of ~2 KiB each (~1 MiB
    // each, over it together).
    for id in 1..=30 {
        h.people(id, "s", vec![]);
        for i in 0..1700 {
            let what = Happened::TerminalStarted {
                terminal: i,
                address: "s/1".into(),
                by: None,
                command: command.clone(),
                conversation: None,
                folder: None,
            };
            h.record(id, "s", what);
        }
        for t in 0..500 {
            let mut what = typed(Some(1), kai(), 10_000 + t);
            if let Happened::TypedInto { address, .. } = &mut what {
                address.clone_from(&far);
            }
            h.record(id, "s", what);
        }
        now.fetch_add(1, Ordering::SeqCst);
        if id <= 10 {
            h.session_ended(id);
        }
    }
    let (total, sum) = totals(&h);
    assert!(total <= MACHINE_BYTES, "{total}");
    assert_eq!(total, sum);
    let inner = h.inner.lock().unwrap();
    // No other entry went; typing entries did, the first ended's first.
    for (id, s) in &inner.sessions {
        assert_eq!(s.entries.len(), 1700 + usize::from(*id <= 10), "session {id}");
        assert!(!s.entries.iter().any(|(e, _)| is_note(e)), "session {id}");
    }
    assert!(inner.sessions[&1].typing_kept() < 500);
    assert_eq!(inner.sessions[&30].typing_kept(), 500);
    assert!(inner.sessions[&1].typing.front().is_some_and(|(e, _)| matches!(e.what, Happened::TypingDropped { .. })));
}

mod golden;
mod released;
