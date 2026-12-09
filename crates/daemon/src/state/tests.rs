//! The state files' tests: each file written and read back, older formats
//! read, newer ones left alone, damaged ones set aside, and atomic writes.

use super::screens::screen_file;
use super::sessions::CUT;
use super::*;
use crate::version::STATE_FORMAT;
use serde::Serialize;
use std::path::PathBuf;
use yori_proto::BuildInfo;

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yori-state-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // As a daemon does when it starts: nothing else makes it.
    make_dir(&dir).unwrap();
    dir
}

fn restart() -> Restart {
    Restart {
        saved_by: crate::version::info("aaaaaaaaaaaa"),
        screens: vec![SavedScreen {
            holder: "aaaaaaaaaaaa".into(),
            instance: 77,
            terminal: 1,
            name: "demo".into(),
            cols: 80,
            rows: 24,
            offset: 1234,
            screen: SavedImage::Snapshot { format: 1, ghostty: "abc".into(), bytes: b"GHOSTSNP".to_vec() },
            approximate: None,
            command: "top".into(),
            socket: Some("1234.sock".into()),
            agent: crate::agent::SavedRecords {
                records: vec![(
                    String::new(),
                    crate::agent::Record {
                        state: yori_proto::AgentState::Blocked,
                        needs: Some(yori_proto::AgentNeeds::Question),
                        app: Some("cargo".into()),
                        title: Some("Fix the login bug".into()),
                        msg: Some("Which branch?".into()),
                        progress: Some(40),
                    },
                )],
                turn: 4,
                held_from: Some(1_800_000_000),
                writer: Some(crate::agent::Writer { pid: 4321, started: Some(99) }),
                asked_at: Some(3),
                moved: true,
            },
        }],
        events: Some(Carried { epoch: 0x5eed, seq: 4321 }),
    }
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
    screen: SavedImage,
    approximate: Option<String>,
    command: String,
    socket: Option<String>,
}

fn v9_screens(screens: Vec<SavedScreen>) -> Vec<V9Screen> {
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
    let Restart { saved_by, screens, .. } = restart();
    let mut bytes = 5u32.to_be_bytes().to_vec();
    bytes.extend(postcard::to_stdvec(&V5 { saved_by, screens: v9_screens(screens) }).unwrap());
    write_atomic(&restart_file(&home), &bytes).unwrap();
    let Loaded::Restart(r) = load_restart(&home).unwrap() else { panic!("not migrated") };
    assert_eq!(r, Restart { events: None, ..without_records() });
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn saved_screens_load_back_and_are_private() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = scratch();
    assert!(matches!(load_restart(&home).unwrap(), Loaded::None));
    save_restart(&home, &restart()).unwrap();
    match load_restart(&home).unwrap() {
        Loaded::Restart(r) => assert_eq!(r, restart()),
        other => panic!("{other:?}"),
    }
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
    let v1 = V1 { saved_by: crate::version::info("aaaaaaaaaaaa"), screens: vec![screen] };
    let mut bytes = 1u32.to_be_bytes().to_vec();
    bytes.extend(postcard::to_stdvec(&v1).unwrap());
    write_atomic(&restart_file(&home), &bytes).unwrap();
    let Loaded::Restart(r) = load_restart(&home).unwrap() else { panic!("not migrated") };
    assert_eq!(r.screens[0].name, "old");
    assert_eq!((r.screens[0].instance, r.screens[0].offset), (7, 99));
    assert_eq!(r.screens[0].screen, SavedImage::Redraw(b"redrawn".to_vec()));
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_late_write_never_makes_a_home_or_its_state_folder_again() {
    let home = scratch();
    std::fs::remove_dir(home.join("state")).unwrap();
    assert!(save_terminals(&home, &Terminals::default()).is_err());
    assert!(save_sessions(&home, &SessionsFile::default()).is_err());
    assert!(save_restart(&home, &restart()).is_err());
    assert!(!home.join("state").exists());
    std::fs::remove_dir_all(&home).unwrap();
    assert!(save_terminals(&home, &Terminals::default()).is_err());
    assert!(!home.exists());
}

#[test]
fn a_newer_format_is_left_alone() {
    let home = scratch();
    let mut bytes = (STATE_FORMAT + 1).to_be_bytes().to_vec();
    bytes.extend(b"whatever a newer build writes");
    write_atomic(&restart_file(&home), &bytes).unwrap();
    assert!(matches!(load_restart(&home).unwrap(), Loaded::TooNew(f) if f == STATE_FORMAT + 1));
    assert_eq!(std::fs::read(restart_file(&home)).unwrap(), bytes, "never reset or rewritten");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn terminal_records_load_back_and_a_newer_format_is_left_alone() {
    let home = scratch();
    make_dir(&home).unwrap();
    assert_eq!(load_terminals(&home).unwrap(), Some((Terminals::default(), vec![])));
    let records = Terminals {
        records: vec![TerminalRecord {
            socket: Some("12.sock".into()),
            instance: 7,
            terminal: 1,
            name: "api/tests".into(),
            token: "0123456789abcdef0123456789abcdef".into(),
            program_session: Some(crate::holder::sweep::Session { id: 4242, started: Some(99) }),
            cgroup: Some("/sys/fs/cgroup/a/yori-holder-1.scope/terminal-1-ab".into()),
            session: Some(InSession { session: 0x9e37_79b9_7f4a_7c15, id: 77, number: 2, name: Some("tests".into()) }),
            seen: vec![(Seer::Owners, 3), (Seer::Key([7; 32]), 1)],
            turns: 4,
            conversation: Some(yori_proto::Conversation { program: "an-agent".into(), id: "0f3a".into() }),
        }],
    };
    save_terminals(&home, &records).unwrap();
    assert_eq!(load_terminals(&home).unwrap(), Some((records.clone(), vec![])));
    // Formats 12 and 13 wrote each record without its conversation.
    let r = &records.records[0];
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
    let without = Terminals { records: vec![TerminalRecord { conversation: None, ..r.clone() }] };
    for format in [12u32, 13] {
        let mut bytes = format.to_be_bytes().to_vec();
        bytes.extend(postcard::to_stdvec(&before).unwrap());
        write_atomic(&terminals_file(&home), &bytes).unwrap();
        assert_eq!(load_terminals(&home).unwrap(), Some((without.clone(), vec![])), "format {format}");
    }
    // Format 2 (no program sessions) is read and migrated forward.
    let old = (vec![(Some("12.sock".to_string()), 7u64, 1u64, "work".to_string(), records.records[0].token.clone())],);
    let mut bytes = 2u32.to_be_bytes().to_vec();
    bytes.extend(postcard::to_stdvec(&old).unwrap());
    write_atomic(&terminals_file(&home), &bytes).unwrap();
    let (migrated, sessions) = load_terminals(&home).unwrap().unwrap();
    assert_eq!((migrated.records[0].program_session, migrated.records[0].cgroup.as_deref()), (None, None));
    assert_eq!(migrated.records[0].token, records.records[0].token);
    assert_eq!((migrated.records[0].session.as_ref(), sessions.len()), (None, 0));
    // Format 3 (M2's: no Yori sessions) too: each such terminal comes
    // back in a session of its own.
    let r = &records.records[0];
    let old = (vec![(
        r.socket.clone(),
        r.instance,
        r.terminal,
        r.name.clone(),
        r.token.clone(),
        r.program_session,
        r.cgroup.clone(),
    )],);
    let mut bytes = 3u32.to_be_bytes().to_vec();
    bytes.extend(postcard::to_stdvec(&old).unwrap());
    write_atomic(&terminals_file(&home), &bytes).unwrap();
    let (migrated, sessions) = load_terminals(&home).unwrap().unwrap();
    let format_3 = TerminalRecord { session: None, seen: Vec::new(), turns: 0, conversation: None, ..r.clone() };
    assert_eq!(migrated.records[0], format_3);
    assert!(sessions.is_empty());
    save_terminals(&home, &records).unwrap();
    let mut newer = (STATE_FORMAT + 1).to_be_bytes().to_vec();
    newer.extend(b"whatever a newer build writes");
    write_atomic(&terminals_file(&home), &newer).unwrap();
    assert_eq!(load_terminals(&home).unwrap(), None);
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn format_4_records_give_their_sessions_to_the_sessions_file() {
    // Format 4 kept each terminal's whole session in its record.
    type V4Session = (u64, String, bool, String, u32, Option<String>);
    type V4Record = (
        Option<String>,
        u64,
        u64,
        String,
        String,
        Option<crate::holder::sweep::Session>,
        Option<String>,
        Option<V4Session>,
    );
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
    let mut bytes = 4u32.to_be_bytes().to_vec();
    bytes.extend(postcard::to_stdvec(&old).unwrap());
    write_atomic(&terminals_file(&home), &bytes).unwrap();
    let (t, sessions) = load_terminals(&home).unwrap().unwrap();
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
    assert_eq!(load_sessions(&home).unwrap(), Some(SessionsFile::default()));
    let file = sessions();
    save_sessions(&home, &file).unwrap();
    assert_eq!(load_sessions(&home).unwrap(), Some(file));
    let mode = std::fs::metadata(sessions_file(&home)).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let mode = std::fs::metadata(home.join("state")).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    let mut newer = (STATE_FORMAT + 1).to_be_bytes().to_vec();
    newer.extend(b"whatever a newer build writes");
    write_atomic(&sessions_file(&home), &newer).unwrap();
    assert_eq!(load_sessions(&home).unwrap(), None);
    std::fs::remove_dir_all(&home).unwrap();
}

/// Two sessions: `api` with a kept terminal, an exited one and one
/// called `tests`; `web` with none listed.
fn sessions() -> SessionsFile {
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
    // Format 15 keeps a written-down start's conversation.
    let mut file = sessions();
    let conversation = yori_proto::Conversation { program: "an-agent".into(), id: "c-1".into() };
    file.sessions[0].terminals[0].conversation = Some(conversation);
    save_sessions(&home, &file).unwrap();
    assert_eq!(load_sessions(&home).unwrap(), Some(file.clone()));
    // Formats 13 and 14 wrote each entry without it.
    let entry = |t: &TerminalEntry| {
        let place = (t.id, t.number, t.name.clone(), t.command.clone(), t.keep, t.folder.clone());
        (place, t.ended.clone(), t.pending, t.started_by, t.started_name.clone(), t.parent, t.outlive)
    };
    let old: Vec<_> = file
        .sessions
        .iter()
        .map(|s| (s.id, s.name.clone(), s.terminals.iter().map(entry).collect::<Vec<_>>()))
        .collect();
    let without = SessionsFile {
        sessions: file
            .sessions
            .iter()
            .map(|s| SessionRecord {
                terminals: s.terminals.iter().map(|t| TerminalEntry { conversation: None, ..t.clone() }).collect(),
                ..s.clone()
            })
            .collect(),
    };
    for format in [13u32, 14] {
        let mut bytes = format.to_be_bytes().to_vec();
        bytes.extend(postcard::to_stdvec(&(old.clone(),)).unwrap());
        write_atomic(&sessions_file(&home), &bytes).unwrap();
        assert_eq!(load_sessions(&home).unwrap(), Some(without.clone()), "format {format}");
    }
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn sessions_in_format_7_are_migrated_with_no_terminal_pending() {
    // Format 7 wrote each terminal as format 8 does, without `pending`.
    let exited = ExitedEntry { code: Some(3), order: 7, cols: 100, rows: 30, approximate: true };
    let kept = (1u64, 1u32, None::<String>, "shell".to_string(), true, Some("/src".to_string()), None::<ExitedEntry>);
    let gone = (2u64, 2u32, Some("tests".to_string()), "cat".to_string(), false, None::<String>, Some(exited.clone()));
    let old = (vec![(42u64, "api".to_string(), vec![kept, gone])],);
    let home = scratch();
    let mut bytes = 7u32.to_be_bytes().to_vec();
    bytes.extend(postcard::to_stdvec(&old).unwrap());
    write_atomic(&sessions_file(&home), &bytes).unwrap();
    let loaded = load_sessions(&home).unwrap().unwrap();
    std::fs::remove_dir_all(&home).unwrap();
    let terminals = &loaded.sessions[0].terminals;
    assert_eq!((loaded.sessions[0].id, loaded.sessions[0].name.as_str(), terminals.len()), (42, "api", 2));
    assert!(terminals[0].keep && terminals[0].folder.as_deref() == Some("/src") && !terminals[0].pending);
    assert_eq!(terminals[1].ended, Some(exited));
    assert!(!terminals[1].pending, "no format-7 build wrote a start down before it");
}

#[test]
fn sessions_in_format_8_are_migrated_with_pending_kept_and_no_starter() {
    // Format 8 wrote each terminal as format 9 does, without `started_by`.
    let pending =
        (1u64, 1u32, None::<String>, "shell".to_string(), true, Some("/src".to_string()), None::<ExitedEntry>, true);
    let settled = (2u64, 2u32, Some("tests".to_string()), "cat".to_string(), false, None::<String>, None, false);
    let old = (vec![(42u64, "api".to_string(), vec![pending, settled])],);
    let home = scratch();
    let mut bytes = 8u32.to_be_bytes().to_vec();
    bytes.extend(postcard::to_stdvec(&old).unwrap());
    write_atomic(&sessions_file(&home), &bytes).unwrap();
    let loaded = load_sessions(&home).unwrap().unwrap();
    std::fs::remove_dir_all(&home).unwrap();
    let terminals = &loaded.sessions[0].terminals;
    assert_eq!(terminals.len(), 2);
    assert!(terminals[0].pending && terminals[0].keep, "pending is kept");
    assert!(!terminals[1].pending);
    assert!(terminals.iter().all(|t| t.started_by.is_none()), "no build before M4 kept who started it");
    // And format 9 round-trips who did, and 11 the name they went by.
    let mut file = loaded.clone();
    file.sessions[0].terminals[0].started_by = Some(crate::grant::Starter::Key([7; 32]));
    file.sessions[0].terminals[1].started_by = Some(crate::grant::Starter::ThisMachine);
    file.sessions[0].terminals[1].started_name = Some("alice".into());
    let home = scratch();
    save_sessions(&home, &file).unwrap();
    assert_eq!(load_sessions(&home).unwrap().unwrap(), file);
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn sessions_in_formats_9_and_10_are_migrated_with_their_starters_and_no_name_for_them() {
    // Formats 9 and 10 wrote each terminal as 11 does, without the name
    // its starter went by.
    let entry = |id: u64, starter| {
        (id, id as u32, None::<String>, "sh".to_string(), false, None::<String>, None::<ExitedEntry>, false, starter)
    };
    let old = (vec![(
        42u64,
        "api".to_string(),
        vec![
            entry(1, Some(crate::grant::Starter::ThisMachine)),
            entry(2, Some(crate::grant::Starter::Key([7; 32]))),
            entry(3, None),
        ],
    )],);
    for format in [9u32, 10] {
        let home = scratch();
        let mut bytes = format.to_be_bytes().to_vec();
        bytes.extend(postcard::to_stdvec(&old).unwrap());
        write_atomic(&sessions_file(&home), &bytes).unwrap();
        let loaded = load_sessions(&home).unwrap().unwrap();
        std::fs::remove_dir_all(&home).unwrap();
        let got: Vec<_> = loaded.sessions[0].terminals.iter().map(|t| (t.started_by, t.started_name.clone())).collect();
        assert_eq!(
            got,
            [
                (Some(crate::grant::Starter::ThisMachine), None),
                (Some(crate::grant::Starter::Key([7; 32])), None),
                (None, None)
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
        events: Option<Carried>,
    }
    let Restart { saved_by, screens, events } = restart();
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
    let mut bytes = 10u32.to_be_bytes().to_vec();
    bytes.extend(postcard::to_stdvec(&V10 { saved_by, screens, events }).unwrap());
    write_atomic(&restart_file(&home), &bytes).unwrap();
    let Loaded::Restart(r) = load_restart(&home).unwrap() else { panic!("not read") };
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
            None::<ExitedEntry>,
            false,
            Some(crate::grant::Starter::ThisMachine),
            Some("alice".to_string()),
        )
    };
    let old = (vec![(42u64, "api".to_string(), vec![entry(1), entry(2)])],);
    let home = scratch();
    let mut bytes = 11u32.to_be_bytes().to_vec();
    bytes.extend(postcard::to_stdvec(&old).unwrap());
    write_atomic(&sessions_file(&home), &bytes).unwrap();
    let loaded = load_sessions(&home).unwrap().unwrap();
    let got: Vec<_> =
        loaded.sessions[0].terminals.iter().map(|t| (t.started_name.clone(), t.parent, t.outlive)).collect();
    assert_eq!(got, [(Some("alice".into()), None, false), (Some("alice".into()), None, false)]);
    // A helper and its parent, read back as written.
    let mut file = loaded;
    file.sessions[0].terminals[1].parent = Some(1);
    file.sessions[0].terminals[1].outlive = true;
    save_sessions(&home, &file).unwrap();
    assert_eq!(load_sessions(&home).unwrap().unwrap(), file);
    // Format 12 wrote this file as 11 did: migrated
    // the same way.
    let mut bytes = 12u32.to_be_bytes().to_vec();
    bytes.extend(postcard::to_stdvec(&old).unwrap());
    write_atomic(&sessions_file(&home), &bytes).unwrap();
    let loaded = load_sessions(&home).unwrap().unwrap();
    let got: Vec<_> = loaded.sessions[0].terminals.iter().map(|t| (t.parent, t.outlive)).collect();
    assert_eq!(got, [(None, false), (None, false)]);
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_format_11_or_12_restart_file_keeps_its_records_and_was_never_asked() {
    // Format 11 kept each terminal's records as 13 does, without the
    // turn it was last asked at.
    type V11Records = (Vec<(String, crate::agent::Record)>, u64, Option<u64>, Option<crate::agent::Writer>);
    #[derive(Serialize)]
    struct V11 {
        saved_by: BuildInfo,
        screens: Vec<(V9Screen, V11Records)>,
        events: Option<Carried>,
    }
    let Restart { saved_by, screens, events } = restart();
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
        let Loaded::Restart(r) = load_restart(&home).unwrap() else { panic!("format {format} not read") };
        std::fs::remove_dir_all(&home).unwrap();
        let want = crate::agent::SavedRecords { asked_at: None, moved: false, ..kept.clone() };
        assert_eq!(r.screens[0].agent, want, "format {format}");
    }
}

#[test]
fn sessions_in_formats_5_and_6_are_migrated_with_no_terminals() {
    // Formats 5 and 6 wrote each session's id and name, nothing more.
    let old = (vec![(u64::MAX - 3, "api-2".to_string()), (42u64, "web".to_string())],);
    for format in [5u32, 6] {
        let home = scratch();
        let mut bytes = format.to_be_bytes().to_vec();
        bytes.extend(postcard::to_stdvec(&old).unwrap());
        write_atomic(&sessions_file(&home), &bytes).unwrap();
        let loaded = load_sessions(&home).unwrap().unwrap();
        let names: Vec<(u64, &str, usize)> =
            loaded.sessions.iter().map(|s| (s.id, s.name.as_str(), s.terminals.len())).collect();
        assert_eq!(names, [(u64::MAX - 3, "api-2", 0), (42, "web", 0)], "format {format}");
        // No build wrote the file before format 5.
        let mut bytes = 4u32.to_be_bytes().to_vec();
        bytes.extend(postcard::to_stdvec(&old).unwrap());
        write_atomic(&sessions_file(&home), &bytes).unwrap();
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
        events: Option<Carried>,
    }
    let home = scratch();
    let Restart { saved_by, screens, events } = restart();
    let encoded = postcard::to_stdvec(&V9 { saved_by, screens: v9_screens(screens), events }).unwrap();
    let mut bytes = 6u32.to_be_bytes().to_vec();
    bytes.extend(&encoded);
    write_atomic(&restart_file(&home), &bytes).unwrap();
    let Loaded::Restart(r) = load_restart(&home).unwrap() else { panic!("not read") };
    assert_eq!(r, without_records());
    let records = Terminals {
        records: vec![TerminalRecord {
            socket: None,
            instance: 7,
            terminal: 1,
            name: "api/1".into(),
            token: "0123456789abcdef0123456789abcdef".into(),
            program_session: None,
            cgroup: None,
            session: Some(InSession { session: 5, id: 10, number: 1, name: None }),
            seen: Vec::new(),
            turns: 0,
            conversation: None,
        }],
    };
    // Formats 5 to 11 wrote each record without what was seen.
    let r = &records.records[0];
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
        let mut bytes = format.to_be_bytes().to_vec();
        bytes.extend(postcard::to_stdvec(&old).unwrap());
        write_atomic(&terminals_file(&home), &bytes).unwrap();
        assert_eq!(load_terminals(&home).unwrap(), Some((records.clone(), vec![])), "format {format}");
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
    assert!(postcard::to_stdvec(&file).unwrap().len() < 4 * MAX_STRING, "a bounded file");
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
        ended: ended.then_some(ExitedEntry { code: Some(1), order: id, cols: 80, rows: 24, approximate: false }),
        pending: false,
        started_by: None,
        started_name: None,
        parent: None,
        outlive: false,
        conversation: None,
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
    assert!(postcard::to_stdvec(&file).unwrap().len() <= max);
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
    save_terminals(&home, &Terminals::default()).unwrap();
    std::fs::remove_dir_all(home.join("state")).unwrap();
    assert!(save_terminals(&home, &Terminals::default()).is_err());
    assert!(save_sessions(&home, &SessionsFile::default()).is_err());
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
