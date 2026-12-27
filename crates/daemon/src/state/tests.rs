//! The state files' tests: each file written and read back, legacy's
//! formats read, newer ones left alone, damaged ones set aside, and atomic
//! writes.

mod at_start;
mod kept;

use super::restart::v15;
use super::screens::screen_file;
use super::sessions::{CUT, v15_sessions};
use super::terminals::v15_terminals;
use super::*;
use serde::Serialize;
use std::path::PathBuf;
use yori_proto::legacy::BuildInfo;

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yori-state-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // As a daemon does when it starts: nothing else makes it.
    make_dir(&dir).unwrap();
    dir
}

/// A restart file as legacy's last format holds it.
fn legacy_restart() -> v15::Restart {
    let build = crate::version::info("aaaaaaaaaaaa");
    v15::Restart {
        saved_by: BuildInfo {
            version: build.version,
            build: build.build,
            generation: build.generation,
            holder_revision: build.holder_revision,
            state_format: build.state_format,
        },
        screens: vec![v15::SavedScreen {
            holder: "aaaaaaaaaaaa".into(),
            instance: 77,
            terminal: 1,
            name: "demo".into(),
            cols: 80,
            rows: 24,
            offset: 1234,
            screen: v15::SavedImage::Snapshot { format: 1, ghostty: "abc".into(), bytes: b"GHOSTSNP".to_vec() },
            approximate: None,
            command: "top".into(),
            socket: Some("1234.sock".into()),
            agent: v15::SavedRecords {
                records: vec![(
                    String::new(),
                    v15::Record {
                        state: yori_proto::legacy::AgentState::Blocked,
                        needs: Some(yori_proto::legacy::AgentNeeds::Question),
                        app: Some("cargo".into()),
                        title: Some("Fix the login bug".into()),
                        msg: Some("Which branch?".into()),
                        progress: Some(40),
                    },
                )],
                turn: 4,
                held_from: Some(1_800_000_000),
                writer: Some(v15::Writer { pid: 4321, started: Some(99) }),
                asked_at: Some(3),
                moved: true,
            },
        }],
        events: Some(v15::Carried { epoch: 0x5eed, seq: 4321 }),
    }
}

/// [`legacy_restart`] as this release has it.
fn restart() -> Restart {
    legacy_restart().into()
}

/// A file read: its value, whatever it kept.
fn read_value<T: std::fmt::Debug, K: std::fmt::Debug>(loaded: Result<Loaded<T, K>>) -> T {
    match loaded.unwrap() {
        Loaded::Read { value, .. } => value,
        other => panic!("read as {other:?}"),
    }
}

/// Write `body` in legacy's state `format` to `path`.
fn write_legacy(path: &Path, format: u32, body: &impl Serialize) {
    let mut bytes = format.to_be_bytes().to_vec();
    bytes.extend(postcard::to_stdvec(body).unwrap());
    write_atomic(path, &bytes).unwrap();
}

/// A screen as formats 2 to 9 wrote it: without status records.
#[derive(Serialize)]
struct V9Screen {
    holder: String,
    instance: u64,
    terminal: u64,
    name: String,
    cols: u16,
    rows: u16,
    offset: u64,
    screen: v15::SavedImage,
    approximate: Option<String>,
    command: String,
    socket: Option<String>,
}

fn v9_screens(screens: Vec<v15::SavedScreen>) -> Vec<V9Screen> {
    screens
        .into_iter()
        .map(|s| V9Screen {
            holder: s.holder,
            instance: s.instance,
            terminal: s.terminal,
            name: s.name,
            cols: s.cols,
            rows: s.rows,
            offset: s.offset,
            screen: s.screen,
            approximate: s.approximate,
            command: s.command,
            socket: s.socket,
        })
        .collect()
}

/// [`restart`] as a file without status records loads.
fn without_records() -> Restart {
    let mut r = restart();
    for s in &mut r.screens {
        s.agent = Default::default();
    }
    r
}

#[test]
fn a_format_5_file_carries_no_events_and_its_screens_load_as_they_were() {
    #[derive(Serialize)]
    struct V5 {
        saved_by: BuildInfo,
        screens: Vec<V9Screen>,
    }
    let home = scratch();
    let v15::Restart { saved_by, screens, .. } = legacy_restart();
    write_legacy(&restart_file(&home), 5, &V5 { saved_by, screens: v9_screens(screens) });
    let r = read_value(load_restart(&home));
    assert_eq!(r, Restart { events: None, ..without_records() });
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn the_forwards_a_daemon_held_load_back_by_machine_and_port() {
    let home = scratch();
    let forward = |key, port, local| super::SavedForward { key: [key; 32], port, local };
    let forwards = vec![forward(1, 3000, 3000), forward(2, 3000, 49152), forward(1, 8080, 8081)];
    let held = Restart { forwards: forwards.clone(), ..restart() };
    save_restart(&home, &held, &mut RestartKept::default()).unwrap();
    let mut read = read_value(load_restart(&home)).forwards;
    read.sort_by_key(|f| (f.key, f.port));
    let mut wanted = forwards;
    wanted.sort_by_key(|f| (f.key, f.port));
    assert_eq!(read, wanted);
}

#[test]
fn saved_screens_load_back_and_are_private() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = scratch();
    assert!(matches!(load_restart(&home).unwrap(), Loaded::None));
    save_restart(&home, &restart(), &mut RestartKept::default()).unwrap();
    assert_eq!(read_value(load_restart(&home)), restart());
    let mode = std::fs::metadata(restart_file(&home)).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let mode = std::fs::metadata(home.join("state")).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    let left: Vec<_> = std::fs::read_dir(home.join("state")).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left, ["restart.state"], "no temp file is left behind");
    consumed_restart(&home);
    assert!(matches!(load_restart(&home).unwrap(), Loaded::None));
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_format_1_file_is_migrated_forward_its_redraws_kept() {
    // A format 1 screen, field by field as it was written.
    type V1Screen = (String, u64, u64, String, u16, u16, u64, Vec<u8>, Option<String>);
    #[derive(Serialize)]
    struct V1 {
        saved_by: BuildInfo,
        screens: Vec<V1Screen>,
    }
    let home = scratch();
    let screen: V1Screen = ("aaaaaaaaaaaa".to_string(), 7, 1, "old".to_string(), 80, 24, 99, b"redrawn".to_vec(), None);
    let v1 = V1 { saved_by: legacy_restart().saved_by, screens: vec![screen] };
    write_legacy(&restart_file(&home), 1, &v1);
    let r = read_value(load_restart(&home));
    assert_eq!(r.screens[0].name, "old");
    assert_eq!((r.screens[0].instance, r.screens[0].offset), (7, 99));
    assert_eq!(r.screens[0].screen, SavedImage::Redraw(b"redrawn".to_vec()));
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_late_write_never_makes_a_home_or_its_state_folder_again() {
    let home = scratch();
    std::fs::remove_dir(home.join("state")).unwrap();
    assert!(save_terminals(&home, &Terminals::default(), &mut TerminalsKept::default()).is_err());
    assert!(save_sessions(&home, &SessionsFile::default(), &mut SessionsKept::default()).is_err());
    assert!(save_restart(&home, &restart(), &mut RestartKept::default()).is_err());
    assert!(!home.join("state").exists());
    std::fs::remove_dir_all(&home).unwrap();
    assert!(save_terminals(&home, &Terminals::default(), &mut TerminalsKept::default()).is_err());
    assert!(!home.exists());
}

/// A file of the next file major, whatever its body.
fn newer() -> Vec<u8> {
    let mut bytes = (FILE_MAJOR + 1).to_be_bytes().to_vec();
    bytes.extend(b"whatever a later file major holds");
    bytes
}

/// What a file left alone says.
fn left_alone<T: std::fmt::Debug, K: std::fmt::Debug>(loaded: Result<Loaded<T, K>>) -> String {
    match loaded.unwrap() {
        Loaded::LeftAlone(file) => file.why.to_string(),
        other => panic!("read as {other:?}"),
    }
}

#[test]
fn a_newer_file_major_is_left_alone() {
    let home = scratch();
    write_atomic(&restart_file(&home), &newer()).unwrap();
    let why = left_alone(load_restart(&home));
    assert!(why.contains(&format!("file major {}", FILE_MAJOR + 1)), "{why}");
    assert_eq!(std::fs::read(restart_file(&home)).unwrap(), newer(), "never reset or rewritten");
    std::fs::remove_dir_all(&home).unwrap();
}

/// A terminal's record as legacy's last format holds it.
fn legacy_record() -> v15_terminals::TerminalRecord {
    v15_terminals::TerminalRecord {
        socket: Some("12.sock".into()),
        instance: 7,
        terminal: 1,
        name: "api/tests".into(),
        token: "0123456789abcdef0123456789abcdef".into(),
        program_session: Some(v15_terminals::Session { id: 4242, started: Some(99) }),
        cgroup: Some("/sys/fs/cgroup/a/yori-holder-1.scope/terminal-1-ab".into()),
        session: Some(v15_terminals::InSession {
            session: 0x9e37_79b9_7f4a_7c15,
            id: 77,
            number: 2,
            name: Some("tests".into()),
        }),
        seen: vec![(v15_terminals::Seer::Owners, 3), (v15_terminals::Seer::Key([7; 32]), 1)],
        turns: 4,
        conversation: Some(yori_proto::legacy::conversation::Conversation {
            program: "an-agent".into(),
            id: "0f3a".into(),
        }),
    }
}

#[test]
fn terminal_records_load_back_and_a_newer_file_major_is_left_alone() {
    let home = scratch();
    make_dir(&home).unwrap();
    assert!(matches!(load_terminals(&home).unwrap(), Loaded::None));
    let mut records = Terminals { records: vec![legacy_record().into()], ..Default::default() };
    records.records[0].holder_major = 1;
    save_terminals(&home, &records, &mut TerminalsKept::default()).unwrap();
    assert_eq!(read_value(load_terminals(&home)), (records.clone(), vec![]));
    // Legacy's records are all of holders of legacy.
    let legacy = |r: TerminalRecord| TerminalRecord { holder_major: LEGACY_MAJOR, ..r };
    // Formats 12 and 13 wrote each record without its conversation.
    let r = legacy_record();
    let before = (vec![(
        r.socket.clone(),
        r.instance,
        r.terminal,
        r.name.clone(),
        r.token.clone(),
        r.program_session,
        r.cgroup.clone(),
        r.session.clone(),
        r.seen.clone(),
        r.turns,
    )],);
    let without = Terminals {
        records: vec![TerminalRecord { conversation: None, ..legacy(records.records[0].clone()) }],
        ..Default::default()
    };
    for format in [12u32, 13] {
        write_legacy(&terminals_file(&home), format, &before);
        assert_eq!(read_value(load_terminals(&home)), (without.clone(), vec![]), "format {format}");
    }
    // Format 2 (no program sessions) is read and migrated forward.
    let old = (vec![(Some("12.sock".to_string()), 7u64, 1u64, "work".to_string(), r.token.clone())],);
    write_legacy(&terminals_file(&home), 2, &old);
    let (migrated, sessions) = read_value(load_terminals(&home));
    assert_eq!((migrated.records[0].program_session, migrated.records[0].cgroup.as_deref()), (None, None));
    assert_eq!(migrated.records[0].token, r.token);
    assert_eq!((migrated.records[0].session.as_ref(), sessions.len()), (None, 0));
    // Format 3 (M2's: no Yori sessions) too: each such terminal comes
    // back in a session of its own.
    let old = (vec![(
        r.socket.clone(),
        r.instance,
        r.terminal,
        r.name.clone(),
        r.token.clone(),
        r.program_session,
        r.cgroup.clone(),
    )],);
    write_legacy(&terminals_file(&home), 3, &old);
    let (migrated, sessions) = read_value(load_terminals(&home));
    let format_3 = TerminalRecord {
        session: None,
        seen: Vec::new(),
        turns: 0,
        conversation: None,
        ..legacy(records.records[0].clone())
    };
    assert_eq!(migrated.records[0], format_3);
    assert!(sessions.is_empty());
    write_atomic(&terminals_file(&home), &newer()).unwrap();
    assert!(left_alone(load_terminals(&home)).contains("file major"));
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn legacys_seen_turns_are_read_as_the_highest_each_person_saw() {
    use v15_terminals::Seer as Legacy;
    let home = scratch();
    let (ann, ben) = ([7; 32], [9; 32]);
    let mut record = legacy_record();
    // Legacy kept a list, which might name a person twice.
    record.seen = vec![(Legacy::Key(ben), 3), (Legacy::Owners, 2), (Legacy::Key(ben), 5), (Legacy::Owners, 1)];
    record.seen.push((Legacy::Key(ann), 4));
    write_legacy(&terminals_file(&home), 15, &v15_terminals::Terminals { records: vec![record] });
    let (read, _) = read_value(load_terminals(&home));
    assert_eq!(read.records[0].seen, [(Seer::Owners, 2), (Seer::Key(ann), 4), (Seer::Key(ben), 5)]);
    save_terminals(&home, &read, &mut TerminalsKept::default()).unwrap();
    assert_eq!(read_value(load_terminals(&home)).0, read, "written in the file major as read");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn format_4_records_give_their_sessions_to_the_sessions_file() {
    // Format 4 kept each terminal's whole session in its record.
    type V4Session = (u64, String, bool, String, u32, Option<String>);
    type V4Record =
        (Option<String>, u64, u64, String, String, Option<v15_terminals::Session>, Option<String>, Option<V4Session>);
    let record = |terminal: u64, session: Option<V4Session>| -> V4Record {
        (None, 7, terminal, "x".into(), "0123456789abcdef0123456789abcdef".into(), None, None, session)
    };
    let api = |number: u32, name: Option<&str>| -> V4Session {
        (11u64, "api".to_string(), false, "api".to_string(), number, name.map(String::from))
    };
    let web = (5u64, "web".to_string(), true, "src".to_string(), 1u32, None);
    let old = (vec![
        record(1, Some(api(1, None))),
        record(2, Some(web)),
        record(3, Some(api(3, Some("tests")))),
        record(4, None),
    ],);
    let home = scratch();
    write_legacy(&terminals_file(&home), 4, &old);
    let (t, sessions) = read_value(load_terminals(&home));
    let placed: Vec<_> =
        t.records.iter().map(|r| r.session.as_ref().map(|s| (s.session, s.number, s.name.clone()))).collect();
    assert_eq!(placed, [Some((11, 1, None)), Some((5, 1, None)), Some((11, 3, Some("tests".into()))), None]);
    // Each terminal gets an id of its own, which format 4 didn't keep.
    let mut ids: Vec<u64> = t.records.iter().filter_map(|r| r.session.as_ref()).map(|s| s.id).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 3);
    let kept: Vec<(u64, &str)> = sessions.iter().map(|s| (s.id, s.name.as_str())).collect();
    assert_eq!(kept, [(11, "api"), (5, "web")], "each once, in the order they came");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn sessions_load_back_are_private_and_a_newer_format_is_left_alone() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = scratch();
    make_dir(&home).unwrap();
    assert!(matches!(load_sessions(&home).unwrap(), Loaded::None));
    let file = sessions();
    save_sessions(&home, &file, &mut SessionsKept::default()).unwrap();
    assert_eq!(read_value(load_sessions(&home)), file);
    let mode = std::fs::metadata(sessions_file(&home)).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let mode = std::fs::metadata(home.join("state")).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    write_atomic(&sessions_file(&home), &newer()).unwrap();
    assert!(left_alone(load_sessions(&home)).contains("file major"));
    std::fs::remove_dir_all(&home).unwrap();
}

/// Two sessions: `api` with a kept terminal, an exited one and one
/// called `tests`; `web` with none listed.
fn sessions() -> SessionsFile {
    legacy_sessions().into()
}

/// [`sessions`] as legacy's last format holds them.
fn legacy_sessions() -> v15_sessions::SessionsFile {
    use v15_sessions::{ExitedEntry, SessionRecord, SessionsFile, TerminalEntry};
    let entry = |id: u64, number: u32| TerminalEntry {
        id,
        number,
        name: None,
        command: "shell".into(),
        keep: false,
        folder: None,
        ended: None,
        pending: false,
        started_by: None,
        started_name: None,
        parent: None,
        outlive: false,
        conversation: None,
    };
    let exited = ExitedEntry { code: Some(3), order: 7, cols: 100, rows: 30, approximate: false };
    SessionsFile {
        sessions: vec![
            SessionRecord {
                id: u64::MAX - 3,
                name: "api-2".into(),
                terminals: vec![
                    TerminalEntry { keep: true, folder: Some("/src/api".into()), ..entry(10, 1) },
                    TerminalEntry { ended: Some(exited), ..entry(11, 2) },
                    TerminalEntry { name: Some("tests".into()), command: "cargo test".into(), ..entry(12, 4) },
                ],
            },
            SessionRecord { id: 42, name: "web".into(), terminals: vec![] },
        ],
    }
}

#[test]
fn sessions_in_formats_13_and_14_are_read_with_no_conversation() {
    let home = scratch();
    make_dir(&home).unwrap();
    // Format 15 kept a written-down start's conversation.
    let mut file = legacy_sessions();
    let conversation = yori_proto::legacy::conversation::Conversation { program: "an-agent".into(), id: "c-1".into() };
    file.sessions[0].terminals[0].conversation = Some(conversation);
    write_legacy(&sessions_file(&home), 15, &file);
    assert_eq!(read_value(load_sessions(&home)), SessionsFile::from(file.clone()));
    // Formats 13 and 14 wrote each entry without it.
    let entry = |t: &v15_sessions::TerminalEntry| {
        let place = (t.id, t.number, t.name.clone(), t.command.clone(), t.keep, t.folder.clone());
        (place, t.ended.clone(), t.pending, t.started_by, t.started_name.clone(), t.parent, t.outlive)
    };
    let old: Vec<_> = file
        .sessions
        .iter()
        .map(|s| (s.id, s.name.clone(), s.terminals.iter().map(entry).collect::<Vec<_>>()))
        .collect();
    let mut without = SessionsFile::from(file);
    without.sessions.iter_mut().flat_map(|s| &mut s.terminals).for_each(|t| t.conversation = None);
    for format in [13u32, 14] {
        write_legacy(&sessions_file(&home), format, &(old.clone(),));
        assert_eq!(read_value(load_sessions(&home)), without, "format {format}");
    }
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn sessions_in_format_7_are_migrated_with_no_terminal_pending() {
    // Format 7 wrote each terminal as format 8 does, without `pending`.
    use v15_sessions::ExitedEntry as Exited;
    let exited = Exited { code: Some(3), order: 7, cols: 100, rows: 30, approximate: true };
    let kept = (1u64, 1u32, None::<String>, "shell".to_string(), true, Some("/src".to_string()), None::<Exited>);
    let gone = (2u64, 2u32, Some("tests".to_string()), "cat".to_string(), false, None::<String>, Some(exited.clone()));
    let old = (vec![(42u64, "api".to_string(), vec![kept, gone])],);
    let home = scratch();
    write_legacy(&sessions_file(&home), 7, &old);
    let loaded = read_value(load_sessions(&home));
    std::fs::remove_dir_all(&home).unwrap();
    let terminals = &loaded.sessions[0].terminals;
    assert_eq!((loaded.sessions[0].id, loaded.sessions[0].name.as_str(), terminals.len()), (42, "api", 2));
    assert!(terminals[0].keep && terminals[0].folder.as_deref() == Some("/src") && !terminals[0].pending);
    let exited = ExitedEntry { code: Some(3), order: 7, cols: 100, rows: 30, approximate: true, ended_by: None };
    assert_eq!(terminals[1].ended, Some(exited));
    assert!(!terminals[1].pending, "no format-7 build wrote a start down before it");
}

#[test]
fn sessions_in_format_8_are_migrated_with_pending_kept_and_no_starter() {
    // Format 8 wrote each terminal as format 9 does, without `started_by`.
    let pending = (
        1u64,
        1u32,
        None::<String>,
        "shell".to_string(),
        true,
        Some("/src".to_string()),
        None::<v15_sessions::ExitedEntry>,
        true,
    );
    let settled = (2u64, 2u32, Some("tests".to_string()), "cat".to_string(), false, None::<String>, None, false);
    let old = (vec![(42u64, "api".to_string(), vec![pending, settled])],);
    let home = scratch();
    write_legacy(&sessions_file(&home), 8, &old);
    let loaded = read_value(load_sessions(&home));
    std::fs::remove_dir_all(&home).unwrap();
    let terminals = &loaded.sessions[0].terminals;
    assert_eq!(terminals.len(), 2);
    assert!(terminals[0].pending && terminals[0].keep, "pending is kept");
    assert!(!terminals[1].pending);
    assert!(
        terminals.iter().all(|t| t.started_by == crate::grant::RecordedStarter::Unnamed),
        "no build before M4 kept who started it"
    );
    // And format 9 round-trips who did, and 11 the name they went by.
    let mut file = loaded.clone();
    file.sessions[0].terminals[0].started_by =
        crate::grant::RecordedStarter::Named(crate::grant::Starter::Key([7; 32]));
    file.sessions[0].terminals[1].started_by = crate::grant::RecordedStarter::Named(crate::grant::Starter::ThisMachine);
    file.sessions[0].terminals[1].started_name = Some("alice".into());
    let home = scratch();
    save_sessions(&home, &file, &mut SessionsKept::default()).unwrap();
    assert_eq!(read_value(load_sessions(&home)), file);
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn sessions_in_formats_9_and_10_are_migrated_with_their_starters_and_no_name_for_them() {
    // Formats 9 and 10 wrote each terminal as 11 does, without the name
    // its starter went by.
    let entry = |id: u64, starter| {
        let ended = None::<v15_sessions::ExitedEntry>;
        (id, id as u32, None::<String>, "sh".to_string(), false, None::<String>, ended, false, starter)
    };
    let old = (vec![(
        42u64,
        "api".to_string(),
        vec![
            entry(1, Some(v15_sessions::Starter::ThisMachine)),
            entry(2, Some(v15_sessions::Starter::Key([7; 32]))),
            entry(3, None),
        ],
    )],);
    for format in [9u32, 10] {
        let home = scratch();
        write_legacy(&sessions_file(&home), format, &old);
        let loaded = read_value(load_sessions(&home));
        std::fs::remove_dir_all(&home).unwrap();
        let got: Vec<_> = loaded.sessions[0].terminals.iter().map(|t| (t.started_by, t.started_name.clone())).collect();
        assert_eq!(
            got,
            [
                (crate::grant::RecordedStarter::Named(crate::grant::Starter::ThisMachine), None),
                (crate::grant::RecordedStarter::Named(crate::grant::Starter::Key([7; 32])), None),
                (crate::grant::RecordedStarter::Unnamed, None)
            ],
            "format {format}"
        );
    }
}

#[test]
fn a_format_10_restart_file_keeps_its_records_without_words_and_from_now() {
    // Format 10 kept each record's state, needs and app, and the turns.
    /// A format 10 record: its state, needs and app.
    type V10Record = (yori_proto::AgentState, Option<yori_proto::AgentNeeds>, Option<String>);
    /// A format 10 screen: format 9's, then its records and turns.
    type V10Screen = (V9Screen, (Vec<(String, V10Record)>, u64));
    #[derive(Serialize)]
    struct V10 {
        saved_by: BuildInfo,
        screens: Vec<V10Screen>,
        events: Option<v15::Carried>,
    }
    let v15::Restart { saved_by, screens, events } = legacy_restart();
    let screens = v9_screens(screens)
        .into_iter()
        .map(|s| {
            let own =
                (yori_proto::AgentState::Blocked, Some(yori_proto::AgentNeeds::Question), Some("cargo".to_string()));
            let records = vec![(String::new(), own)];
            (s, (records, 4u64))
        })
        .collect();
    let home = scratch();
    write_legacy(&restart_file(&home), 10, &V10 { saved_by, screens, events });
    let r = read_value(load_restart(&home));
    std::fs::remove_dir_all(&home).unwrap();
    let agent = &r.screens[0].agent;
    let own = crate::agent::Record {
        state: yori_proto::AgentState::Blocked,
        needs: Some(yori_proto::AgentNeeds::Question),
        app: Some("cargo".into()),
        title: None,
        msg: None,
        progress: None,
    };
    assert_eq!(
        *agent,
        crate::agent::SavedRecords {
            records: vec![(String::new(), own)],
            turn: 4,
            held_from: None,
            writer: None,
            asked_at: None,
            moved: false,
        }
    );
    // Carried on, its state holds from when it is read.
    let before = crate::identity::now();
    let back = crate::agent::Records::restored(agent.clone());
    assert!(back.info().is_some_and(|i| i.since >= before && i.turn == 4));
}

#[test]
fn sessions_in_formats_11_and_12_are_migrated_with_no_helpers() {
    // Format 11 wrote each terminal as 13 does, without its parent.
    let entry = |id: u64| {
        (
            id,
            id as u32,
            None::<String>,
            "sh".to_string(),
            false,
            None::<String>,
            None::<v15_sessions::ExitedEntry>,
            false,
            Some(v15_sessions::Starter::ThisMachine),
            Some("alice".to_string()),
        )
    };
    let old = (vec![(42u64, "api".to_string(), vec![entry(1), entry(2)])],);
    let home = scratch();
    write_legacy(&sessions_file(&home), 11, &old);
    let loaded = read_value(load_sessions(&home));
    let got: Vec<_> =
        loaded.sessions[0].terminals.iter().map(|t| (t.started_name.clone(), t.parent, t.outlive)).collect();
    assert_eq!(got, [(Some("alice".into()), None, false), (Some("alice".into()), None, false)]);
    // A helper and its parent, read back as written.
    let mut file = loaded;
    file.sessions[0].terminals[1].parent = Some(1);
    file.sessions[0].terminals[1].outlive = true;
    save_sessions(&home, &file, &mut SessionsKept::default()).unwrap();
    assert_eq!(read_value(load_sessions(&home)), file);
    // Format 12 wrote this file as 11 did: migrated
    // the same way.
    write_legacy(&sessions_file(&home), 12, &old);
    let loaded = read_value(load_sessions(&home));
    let got: Vec<_> = loaded.sessions[0].terminals.iter().map(|t| (t.parent, t.outlive)).collect();
    assert_eq!(got, [(None, false), (None, false)]);
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_format_11_or_12_restart_file_keeps_its_records_and_was_never_asked() {
    // Format 11 kept each terminal's records as 13 does, without the
    // turn it was last asked at.
    type V11Records = (Vec<(String, v15::Record)>, u64, Option<u64>, Option<v15::Writer>);
    #[derive(Serialize)]
    struct V11 {
        saved_by: BuildInfo,
        screens: Vec<(V9Screen, V11Records)>,
        events: Option<v15::Carried>,
    }
    let v15::Restart { saved_by, screens, events } = legacy_restart();
    let kept = screens[0].agent.clone();
    let screens = v9_screens(screens)
        .into_iter()
        .map(|s| (s, (kept.records.clone(), kept.turn, kept.held_from, kept.writer)))
        .collect();
    let body = postcard::to_stdvec(&V11 { saved_by, screens, events }).unwrap();
    // Format 12 wrote it as 11 did.
    for format in [11u32, 12] {
        let home = scratch();
        let mut bytes = format.to_be_bytes().to_vec();
        bytes.extend(&body);
        write_atomic(&restart_file(&home), &bytes).unwrap();
        let r = read_value(load_restart(&home));
        std::fs::remove_dir_all(&home).unwrap();
        let want = crate::agent::SavedRecords { asked_at: None, moved: false, ..kept.clone().into() };
        assert_eq!(r.screens[0].agent, want, "format {format}");
    }
}

#[test]
fn sessions_in_formats_5_and_6_are_migrated_with_no_terminals() {
    // Formats 5 and 6 wrote each session's id and name, nothing more.
    let old = (vec![(u64::MAX - 3, "api-2".to_string()), (42u64, "web".to_string())],);
    for format in [5u32, 6] {
        let home = scratch();
        write_legacy(&sessions_file(&home), format, &old);
        let loaded = read_value(load_sessions(&home));
        let names: Vec<(u64, &str, usize)> =
            loaded.sessions.iter().map(|s| (s.id, s.name.as_str(), s.terminals.len())).collect();
        assert_eq!(names, [(u64::MAX - 3, "api-2", 0), (42, "web", 0)], "format {format}");
        // No build wrote the file before format 5.
        write_legacy(&sessions_file(&home), 4, &old);
        assert!(load_sessions(&home).is_err());
        std::fs::remove_dir_all(&home).unwrap();
    }
}

#[test]
fn restart_and_terminal_files_of_formats_5_and_6_read_as_they_were() {
    // `restart.state` is the same file in formats 6 to 9, and
    // `terminals.state` in formats 5 to 10: only the version differs.
    #[derive(Serialize)]
    struct V9 {
        saved_by: BuildInfo,
        screens: Vec<V9Screen>,
        events: Option<v15::Carried>,
    }
    let home = scratch();
    let v15::Restart { saved_by, screens, events } = legacy_restart();
    write_legacy(&restart_file(&home), 6, &V9 { saved_by, screens: v9_screens(screens), events });
    assert_eq!(read_value(load_restart(&home)), without_records());
    let r = v15_terminals::TerminalRecord {
        socket: None,
        instance: 7,
        terminal: 1,
        name: "api/1".into(),
        token: "0123456789abcdef0123456789abcdef".into(),
        program_session: None,
        cgroup: None,
        session: Some(v15_terminals::InSession { session: 5, id: 10, number: 1, name: None }),
        seen: Vec::new(),
        turns: 0,
        conversation: None,
    };
    let records = Terminals { records: vec![r.clone().into()], ..Default::default() };
    // Formats 5 to 11 wrote each record without what was seen.
    let old = (vec![(
        r.socket.clone(),
        r.instance,
        r.terminal,
        r.name.clone(),
        r.token.clone(),
        r.program_session,
        r.cgroup.clone(),
        r.session.clone(),
    )],);
    for format in [5u32, 6, 11] {
        write_legacy(&terminals_file(&home), format, &old);
        assert_eq!(read_value(load_terminals(&home)), (records.clone(), vec![]), "format {format}");
    }
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_huge_command_or_folder_is_cut_on_a_character_boundary_and_marked() {
    let huge = "é".repeat(10_000);
    let cut = capped(&huge);
    assert!(cut.len() <= MAX_STRING && cut.ends_with(CUT) && cut.starts_with("éé"), "{}", cut.len());
    assert_eq!(capped("cargo test"), "cargo test");
    let mut file = sessions();
    file.sessions[0].terminals[0].command = huge.clone();
    file.sessions[0].terminals[0].folder = Some(huge);
    assert_eq!(file.bound(MAX_SESSIONS_WRITTEN).unwrap(), 0);
    let t = &file.sessions[0].terminals[0];
    assert!(t.command.len() <= MAX_STRING && t.folder.as_ref().unwrap().len() <= MAX_STRING);
    assert!(file.encoded_len() < 4 * MAX_STRING, "a bounded file");
}

#[test]
fn the_file_stays_within_its_limit_leaving_out_exited_terminals_first_and_never_a_kept_one() {
    // Many sessions, each with 32 exited terminals with the longest
    // commands, and one kept: far more than the limit given.
    let entry = |id: u64, ended: bool, keep: bool| TerminalEntry {
        id,
        number: (id % 1000) as u32 + 1,
        name: None,
        command: "x".repeat(MAX_STRING * 2),
        keep,
        folder: Some("/".repeat(MAX_STRING * 2)),
        ended: ended.then_some(ExitedEntry {
            code: Some(1),
            order: id,
            cols: 80,
            rows: 24,
            approximate: false,
            ended_by: None,
        }),
        pending: false,
        started_by: crate::grant::RecordedStarter::Unnamed,
        token_hash: None,
        started_name: None,
        parent: None,
        outlive: false,
        conversation: None,
        mic_ready: false,
    };
    let mut file = SessionsFile {
        sessions: (0..40u64)
            .map(|s| SessionRecord {
                id: s,
                name: format!("s{s}"),
                terminals: (0..32)
                    .map(|n| entry(s * 1000 + n, true, false))
                    .chain([entry(s * 1000 + 999, false, true)])
                    .collect(),
            })
            .collect(),
    };
    let max = 1 << 20;
    let left_out = file.bound(max).unwrap();
    assert!(left_out > 0);
    assert!(file.encoded_len() <= max);
    let kept = file.sessions.iter().flat_map(|s| &s.terminals).filter(|t| t.keep).count();
    assert_eq!(kept, 40, "every kept terminal stays");
    // Those that exited last stay; those that exited first went.
    let orders: Vec<u64> =
        file.sessions.iter().flat_map(|s| &s.terminals).filter_map(|t| t.ended.as_ref()).map(|e| e.order).collect();
    let first_left = orders.iter().min().copied().unwrap_or(u64::MAX);
    assert!(orders.iter().all(|o| *o >= first_left) && !orders.contains(&0), "{orders:?}");
    // Kept terminals alone that don't fit: an error, nothing to write.
    let mut too_many = SessionsFile {
        sessions: vec![SessionRecord {
            id: 1,
            name: "k".into(),
            terminals: (0..400).map(|n| entry(n, false, true)).collect(),
        }],
    };
    assert!(too_many.bound(max).is_err());
}

#[test]
fn an_exited_screen_is_kept_in_a_file_of_its_own_and_pruned_once_not_listed() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = scratch();
    save_screen(&home, 7, b"\x1b[Hlast words").unwrap();
    save_screen(&home, 8, b"other").unwrap();
    assert_eq!(load_screen(&home, 7).as_deref(), Some(&b"\x1b[Hlast words"[..]));
    let mode = std::fs::metadata(screen_file(&home, 7)).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let mode = std::fs::metadata(screens_dir(&home)).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    assert!(save_screen(&home, 9, &vec![0; MAX_SAVED_SCREEN + 1]).is_err(), "too big to keep");
    prune_screens(&home, &[8].into());
    assert_eq!((load_screen(&home, 7), load_screen(&home, 8).is_some()), (None, true));
    remove_screen(&home, 8);
    assert!(load_screen(&home, 8).is_none());
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn temp_files_of_processes_gone_are_cleaned_up_and_this_ones_are_left() {
    let home = scratch();
    let dir = home.join("state");
    // A pid no process has (above the kernel's maximum).
    let gone = dir.join(".sessions.state.4294967.tmp");
    let mine = dir.join(format!(".sessions.state.{}.tmp", std::process::id()));
    let other = dir.join("sessions.state");
    for f in [&gone, &mine, &other] {
        std::fs::write(f, b"x").unwrap();
    }
    clean_temps(&dir);
    assert!(!gone.exists() && mine.exists() && other.exists());
    // A pid too big for any process is left alone, whatever the last
    // error was (here: the one a gone process just gave).
    let huge = dir.join(format!(".sessions.state.{}.tmp", u32::MAX));
    std::fs::write(&huge, b"x").unwrap();
    // SAFETY: kill with signal 0 only asks; no process has this pid.
    assert_ne!(unsafe { libc::kill(4_294_967, 0) }, 0);
    clean_temps(&dir);
    assert!(huge.exists(), "a temp file was judged by a stale errno");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_write_after_its_state_folder_is_gone_writes_nothing() {
    // A daemon's background writes outlive a test that removed its
    // home: they must leave nothing behind.
    let home = scratch();
    make_dir(&home).unwrap();
    save_terminals(&home, &Terminals::default(), &mut TerminalsKept::default()).unwrap();
    std::fs::remove_dir_all(home.join("state")).unwrap();
    assert!(save_terminals(&home, &Terminals::default(), &mut TerminalsKept::default()).is_err());
    assert!(save_sessions(&home, &SessionsFile::default(), &mut SessionsKept::default()).is_err());
    assert!(!home.join("state").exists(), "the folder isn't made again");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_damaged_file_is_an_error() {
    let home = scratch();
    write_atomic(&restart_file(&home), &[0, 0, 0, 1, 0xff]).unwrap();
    assert!(load_restart(&home).is_err());
    write_atomic(&restart_file(&home), &[0]).unwrap();
    assert!(load_restart(&home).is_err());
    std::fs::remove_dir_all(&home).unwrap();
}
