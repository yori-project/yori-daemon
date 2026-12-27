//! The state files held to golden bytes, beside their readers:
//!
//! - **legacy's** (`golden/0.1.1/<kind>/`, captured from 0.1.1's writers):
//!   each read by this build's legacy reader to the frozen sample it was
//!   made from, field by field as their `Debug` shows them (so two fields
//!   of one type swapped on the way are caught), then written in the
//!   file major and read back the same (`reads_*_until_legacy_goes`).
//! - **this release's** (`golden/0.1.2/<kind>/`): each kind written by
//!   this build's writer from samples, compared with its golden file
//!   (`release_writes_*`, which goes once the writer stops being 0.1.2's);
//!   and each golden file read to the value its `Debug` golden (`.txt`)
//!   shows, which lasts as long as the file major does (`reads_*_of_0_1_2`).
//!
//! - **added since** (`golden/<release>/<kind>/`): a kind's fields a later
//!   release added, every one set, which no sample made from the types'
//!   shape sets (legacy has no place for them), written and read back the
//!   same, and read as their `Debug` golden shows for as long as the file
//!   major lasts (`release_writes_who_ended_a_terminal`,
//!   `release_writes_forwards_in_restart_state`).
//!
//! With `YORI_GOLDEN=write`, the golden files are written instead.

use super::restart::v15;
use super::sessions::v15_sessions;
use super::terminals::v15_terminals;
use super::*;
use crate::golden::put;
use crate::grant::RecordedStarter;
use crate::worktrees::scratch::Scratch;
use std::fmt::Debug;
use yori_golden::{GoldenFolder, samples};

/// This release's golden files.
fn golden() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.2"))
}

/// A scratch home with its `state/`, as a daemon makes it when it starts.
fn home() -> Scratch {
    let home = Scratch::new();
    make_dir(home.path()).unwrap();
    home
}

/// The golden file of a kind's `number`th sample, and of what it reads as.
fn file(kind: &str, number: usize) -> String {
    format!("{kind}/{kind}-{number}.state")
}

fn shown_file(kind: &str, number: usize) -> String {
    format!("{kind}/{kind}-{number}.txt")
}

/// The number at the start of the file at `path`.
fn number_of(path: &Path) -> u32 {
    let bytes = std::fs::read(path).unwrap();
    u32::from_be_bytes(bytes[..4].try_into().unwrap())
}

/// A file read: its value and its kept parts.
fn read<T: Debug, K: Debug>(loaded: Loaded<T, K>, what: &str) -> (T, K) {
    match loaded {
        Loaded::Read { value, kept } => (value, kept),
        other => panic!("{what}: read as {other:?}"),
    }
}

#[test]
fn reads_restart_state_until_legacy_goes() {
    let samples = samples::<v15::Restart>();
    for (number, sample) in (1..).zip(&samples) {
        let (home, name) = (home(), file("restart", number));
        put(&name, &restart_file(home.path()));
        let (read_now, mut kept) = read(load_restart(home.path()).unwrap(), &name);
        let saved_by = (&read_now.saved_by.release, &read_now.saved_by.build);
        assert_eq!(saved_by, (&sample.saved_by.version, &sample.saved_by.build), "{name}: saved by another");
        let shown = |screens: &dyn Debug, events: &dyn Debug| format!("{screens:?} {events:?}");
        assert_eq!(
            shown(&read_now.screens, &read_now.events),
            shown(&sample.screens, &sample.events),
            "{name}: read otherwise"
        );
        save_restart(home.path(), &read_now, &mut kept).unwrap();
        assert_eq!(number_of(&restart_file(home.path())), FILE_MAJOR, "{name}: written in the file major");
        let (again, _) = read(load_restart(home.path()).unwrap(), &name);
        assert_eq!(again, read_now, "{name}: written again otherwise");
    }
    assert_eq!(crate::golden::folder().names("restart").len(), samples.len(), "golden files without a sample");
}

#[test]
fn release_writes_restart_state_in_its_file_major() {
    for (number, sample) in (1..).zip(restart_samples()) {
        let (home, name) = (home(), file("restart", number));
        save_restart(home.path(), &sample, &mut RestartKept::default()).unwrap();
        golden().check(&name, &std::fs::read(restart_file(home.path())).unwrap());
        let (read_back, _) = read(load_restart(home.path()).unwrap(), &name);
        assert_eq!(read_back, sample, "{name}: read back otherwise");
        golden().check(&shown_file("restart", number), format!("{read_back:#?}\n").as_bytes());
    }
}

#[test]
fn reads_restart_state_of_0_1_2() {
    for number in 1..=golden().names("restart").len() / 2 {
        let home = home();
        std::fs::write(restart_file(home.path()), golden().read(&file("restart", number))).unwrap();
        let (read_now, _) = read(load_restart(home.path()).unwrap(), &file("restart", number));
        golden().check(&shown_file("restart", number), format!("{read_now:#?}\n").as_bytes());
    }
}

/// This release's samples of a restart file: legacy's, as this release
/// reads them.
fn restart_samples() -> Vec<Restart> {
    samples::<v15::Restart>().into_iter().map(Restart::from).collect()
}

/// A restart file carrying the forwards a daemon held: written, held to
/// its golden file, read back the same, and read as its `Debug` golden
/// shows.
#[test]
fn release_writes_forwards_in_restart_state() {
    let golden = GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.7"));
    let forward = |key, port, local| SavedForward { key: [key; 32], port, local };
    let forwards = vec![forward(0xa5, 3000, 3000), forward(0x5a, 65535, 49152)];
    let sample = Restart { forwards, ..restart_samples().pop().expect("a sample") };
    let home = home();
    save_restart(home.path(), &sample, &mut RestartKept::default()).unwrap();
    golden.check("restart/forwards.state", &std::fs::read(restart_file(home.path())).unwrap());
    let (read_back, _) = read(load_restart(home.path()).unwrap(), "restart/forwards.state");
    assert_eq!(read_back, sample, "restart: read back otherwise");
    golden.check("restart/forwards.txt", format!("{read_back:#?}\n").as_bytes());
}

#[test]
fn reads_terminals_state_until_legacy_goes() {
    let samples = samples::<v15_terminals::Terminals>();
    for (number, sample) in (1..).zip(&samples) {
        let (home, name) = (home(), file("terminals", number));
        put(&name, &terminals_file(home.path()));
        let ((read_now, moved), mut kept) = read(load_terminals(home.path()).unwrap(), &name);
        assert!(moved.is_empty(), "{name}: no sessions moved out of it");
        // Every record legacy kept is of a holder of legacy, and names no
        // starter (its terminal's is given as it is adopted) nor anyone
        // ending its program.
        let shown = format!("{read_now:?}").replace(&format!(", holder_major: {LEGACY_MAJOR}"), "");
        let shown = shown
            .replace(", starter: Unnamed", "")
            .replace(", ending_by: None", "")
            .replace(", ended: []", "")
            .replace(", token_key_fingerprint: None", "");
        assert_eq!(shown, format!("{:?}", highest_turn_each(sample)), "{name}: read otherwise");
        save_terminals(home.path(), &read_now, &mut kept).unwrap();
        assert_eq!(number_of(&terminals_file(home.path())), FILE_MAJOR, "{name}: written in the file major");
        let ((again, _), _) = read(load_terminals(home.path()).unwrap(), &name);
        assert_eq!(again, read_now, "{name}: written again otherwise");
    }
    assert_eq!(crate::golden::folder().names("terminals").len(), samples.len(), "golden files without a sample");
}

#[test]
fn release_writes_terminals_state_in_its_file_major() {
    for (number, sample) in (1..).zip(terminals_samples()) {
        let (home, name) = (home(), file("terminals", number));
        save_terminals(home.path(), &sample, &mut TerminalsKept::default()).unwrap();
        golden().check(&name, &std::fs::read(terminals_file(home.path())).unwrap());
        let ((read_back, _), _) = read(load_terminals(home.path()).unwrap(), &name);
        assert_eq!(read_back, sample, "{name}: read back otherwise");
        golden().check(&shown_file("terminals", number), format!("{read_back:#?}\n").as_bytes());
    }
}

#[test]
fn reads_terminals_state_of_0_1_2() {
    for number in 1..=golden().names("terminals").len() / 2 {
        let home = home();
        std::fs::write(terminals_file(home.path()), golden().read(&file("terminals", number))).unwrap();
        let ((read_now, _), _) = read(load_terminals(home.path()).unwrap(), &file("terminals", number));
        golden().check(&shown_file("terminals", number), format!("{read_now:#?}\n").as_bytes());
    }
}

/// Legacy's `t` with the highest turn each person has seen alone, owners
/// first, then members by key: legacy kept a list, and its samples, made
/// from the type's shape, name the owners twice.
fn highest_turn_each(t: &v15_terminals::Terminals) -> v15_terminals::Terminals {
    let mut t = t.clone();
    for record in &mut t.records {
        let mut highest: std::collections::BTreeMap<Option<[u8; 32]>, u64> = Default::default();
        for (seer, turn) in &record.seen {
            let key = match seer {
                v15_terminals::Seer::Owners => None,
                v15_terminals::Seer::Key(key) => Some(*key),
            };
            let kept = highest.entry(key).or_insert(*turn);
            *kept = (*kept).max(*turn);
        }
        let seer = |key: Option<[u8; 32]>| key.map_or(v15_terminals::Seer::Owners, v15_terminals::Seer::Key);
        record.seen = highest.into_iter().map(|(key, turn)| (seer(key), turn)).collect();
    }
    t
}

/// The protocol major the samples' holders speak: one after legacy's, so
/// it is written.
const SAMPLE_HOLDER_MAJOR: u32 = 1;

/// This release's samples of the terminals' records: legacy's, as this
/// release reads them, each of a holder of major 1, the last with the
/// tokens of ended terminals and the token key's fingerprint, which legacy
/// never kept.
fn terminals_samples() -> Vec<Terminals> {
    // Each kind of starter, in turn, across the samples' records.
    let mut starters = [
        RecordedStarter::Named(crate::grant::Starter::Key([0xa5; 32])),
        RecordedStarter::Named(crate::grant::Starter::ThisMachine),
        RecordedStarter::Unknown,
        RecordedStarter::Unnamed,
    ]
    .into_iter()
    .cycle();
    let of_major_1 = |t: v15_terminals::Terminals| {
        let mut t = Terminals::from(t);
        t.records.iter_mut().for_each(|r| r.holder_major = SAMPLE_HOLDER_MAJOR);
        t.records.iter_mut().zip(&mut starters).for_each(|(r, s)| r.starter = s);
        t
    };
    let mut samples: Vec<Terminals> = samples::<v15_terminals::Terminals>().into_iter().map(of_major_1).collect();
    let ended = |n: u64, starter| EndedToken { token: format!("{n:032x}"), terminal: n, starter };
    let last = samples.last_mut().expect("a sample");
    last.token_key_fingerprint = Some([0x3c; 32]);
    last.ended = vec![
        ended(7, RecordedStarter::Named(crate::grant::Starter::Key([0x5a; 32]))),
        ended(8, RecordedStarter::Unnamed),
        ended(9, RecordedStarter::Unknown),
    ];
    samples
}

#[test]
fn reads_sessions_state_until_legacy_goes() {
    let samples = samples::<v15_sessions::SessionsFile>();
    for (number, sample) in (1..).zip(&samples) {
        let (home, name) = (home(), file("sessions", number));
        put(&name, &sessions_file(home.path()));
        let (read_now, mut kept) = read(load_sessions(home.path()).unwrap(), &name);
        // Legacy's starter was an option: named, or nobody named; it kept
        // no token's hash, nor who ended a terminal.
        let shown = format!("{read_now:?}").replace("started_by: Named(", "started_by: Some(");
        let shown = shown
            .replace("started_by: Unnamed", "started_by: None")
            .replace(", token_hash: None", "")
            .replace(", ended_by: None", "")
            .replace(", mic_ready: false", "");
        assert_eq!(shown, format!("{sample:?}"), "{name}: read otherwise");
        save_sessions(home.path(), &read_now, &mut kept).unwrap();
        assert_eq!(number_of(&sessions_file(home.path())), FILE_MAJOR, "{name}: written in the file major");
        let (again, _) = read(load_sessions(home.path()).unwrap(), &name);
        assert_eq!(again, read_now, "{name}: written again otherwise");
    }
    assert_eq!(crate::golden::folder().names("sessions").len(), samples.len(), "golden files without a sample");
}

/// This release's samples of the sessions file: legacy's, as this release
/// reads them, the last terminal of the last naming a starter nobody can
/// know and carrying its token's hash, which only this release writes.
fn sessions_samples() -> Vec<SessionsFile> {
    let mut samples: Vec<SessionsFile> =
        samples::<v15_sessions::SessionsFile>().into_iter().map(SessionsFile::from).collect();
    let last = samples.last_mut().and_then(|f| f.sessions.last_mut()).and_then(|s| s.terminals.last_mut());
    let last = last.expect("a sample with a terminal");
    last.started_by = RecordedStarter::Unknown;
    last.token_hash = Some(crate::holder::sweep::TokenHash([0x5c; 32]));
    samples
}

#[test]
fn release_writes_sessions_state_in_its_file_major() {
    for (number, sample) in (1..).zip(sessions_samples()) {
        let (home, name) = (home(), file("sessions", number));
        save_sessions(home.path(), &sample, &mut SessionsKept::default()).unwrap();
        golden().check(&name, &std::fs::read(sessions_file(home.path())).unwrap());
        let (read_back, _) = read(load_sessions(home.path()).unwrap(), &name);
        assert_eq!(read_back, sample, "{name}: read back otherwise");
        golden().check(&shown_file("sessions", number), format!("{read_back:#?}\n").as_bytes());
    }
}

#[test]
fn reads_sessions_state_of_0_1_2() {
    for number in 1..=golden().names("sessions").len() / 2 {
        let home = home();
        std::fs::write(sessions_file(home.path()), golden().read(&file("sessions", number))).unwrap();
        let (read_now, _) = read(load_sessions(home.path()).unwrap(), &file("sessions", number));
        golden().check(&shown_file("sessions", number), format!("{read_now:#?}\n").as_bytes());
    }
}

/// Each kind of device that can end a terminal, with the name it had.
fn enders() -> [crate::grant::Ender; 2] {
    use crate::grant::{Ender, Starter};
    [
        Ender { device: Starter::ThisMachine, name: "studio".into() },
        Ender { device: Starter::Key([0xa5; 32]), name: "kai".into() },
    ]
}

/// A running terminal's record naming who is ending it, and an exited
/// terminal's entry naming who ended it: each written, held to its golden
/// file, read back the same, and read as its `Debug` golden shows.
#[test]
fn release_writes_who_ended_a_terminal() {
    let golden = GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.4"));
    let mut records = terminals_samples().pop().expect("a sample");
    records.records.iter_mut().zip(enders().into_iter().cycle()).for_each(|(r, by)| r.ending_by = Some(by));
    assert!(records.records.len() >= 2, "every kind of ender written");
    let home = home();
    save_terminals(home.path(), &records, &mut TerminalsKept::default()).unwrap();
    golden.check("terminals/ended-by.state", &std::fs::read(terminals_file(home.path())).unwrap());
    let ((read_back, _), _) = read(load_terminals(home.path()).unwrap(), "terminals/ended-by.state");
    assert_eq!(read_back, records, "terminals: read back otherwise");
    golden.check("terminals/ended-by.txt", format!("{read_back:#?}\n").as_bytes());

    let mut sessions = sessions_samples().pop().expect("a sample");
    let exited = sessions.sessions.iter_mut().flat_map(|s| &mut s.terminals).filter_map(|t| t.ended.as_mut());
    let set = exited.zip(enders().into_iter().cycle()).map(|(e, by)| e.ended_by = Some(by)).count();
    assert!(set >= 2, "every kind of ender written");
    save_sessions(home.path(), &sessions, &mut SessionsKept::default()).unwrap();
    golden.check("sessions/ended-by.state", &std::fs::read(sessions_file(home.path())).unwrap());
    let (read_back, _) = read(load_sessions(home.path()).unwrap(), "sessions/ended-by.state");
    assert_eq!(read_back, sessions, "sessions: read back otherwise");
    golden.check("sessions/ended-by.txt", format!("{read_back:#?}\n").as_bytes());
}

/// The exited terminal whose last screen is kept, and the screen.
const SCREEN_TERMINAL: u64 = 7;
const REDRAW: &[u8] = b"\x1b[H\x1b[2Jcargo test\r\n\x1b[32mok\x1b[0m";

fn screen_name() -> String {
    format!("screen/{SCREEN_TERMINAL:016x}.screen")
}

#[test]
fn reads_a_screen_until_legacy_goes() {
    let home = home();
    std::fs::create_dir_all(screens_dir(home.path())).unwrap();
    let path = screens::screen_file(home.path(), SCREEN_TERMINAL);
    put(&screen_name(), &path);
    assert_eq!(load_screen(home.path(), SCREEN_TERMINAL).as_deref(), Some(REDRAW), "read otherwise");
    assert!(write_legacy_screens_again(home.path()).is_empty(), "every screen read");
    assert_eq!(number_of(&path), FILE_MAJOR, "written in the file major");
    assert_eq!(load_screen(home.path(), SCREEN_TERMINAL).as_deref(), Some(REDRAW), "written again otherwise");
}

#[test]
fn release_writes_a_screen_in_its_file_major() {
    let home = home();
    save_screen(home.path(), SCREEN_TERMINAL, REDRAW).unwrap();
    golden().check(&screen_name(), &std::fs::read(screens::screen_file(home.path(), SCREEN_TERMINAL)).unwrap());
}

#[test]
fn reads_a_screen_of_0_1_2() {
    let home = home();
    std::fs::create_dir_all(screens_dir(home.path())).unwrap();
    std::fs::write(screens::screen_file(home.path(), SCREEN_TERMINAL), golden().read(&screen_name())).unwrap();
    assert_eq!(load_screen(home.path(), SCREEN_TERMINAL).as_deref(), Some(REDRAW), "read otherwise");
}
