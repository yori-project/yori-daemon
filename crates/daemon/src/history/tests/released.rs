//! Histories as released builds wrote them, read back by this one: every
//! format a release wrote is read, none of it moved aside, and a newer
//! build's is left as it is and never written over.
//!
//! `v0.4.28.log` (format 1) and `v0.4.29.log` (format 2) are whole files
//! those releases wrote: each release's `yori-linux-x86_64`, run in a
//! scratch home by a user called alice, started a session in a folder
//! called `api` whose one terminal ran `/bin/sh -c 'exit 3'`, then
//! removed it, which ended the session.

use super::*;
use yori_net::file_format::FileFormat;

const V0_4_28: &[u8] = include_bytes!("v0.4.28.log");
const V0_4_29: &[u8] = include_bytes!("v0.4.29.log");

/// A scratch home whose history folder holds session 7's file, `bytes`.
fn home_with(bytes: &[u8]) -> (Scratch, PathBuf) {
    let home = Scratch::new();
    std::fs::create_dir_all(dir(&home.0)).unwrap();
    let path = file(&dir(&home.0), 7);
    std::fs::write(&path, bytes).unwrap();
    (home, path)
}

/// The names of the files in `home`'s history folder.
fn files(home: &Scratch) -> Vec<String> {
    let mut names: Vec<String> =
        std::fs::read_dir(dir(&home.0)).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into()).collect();
    names.sort();
    names
}

/// What each release's file holds, its terminal's id `terminal`.
fn as_released(terminal: u64) -> Vec<Happened> {
    let alice = Person { name: "alice".into(), fingerprint: None, you: true, this_device: false };
    let address = || "api/1".to_string();
    let moved = |from: Option<&Person>, to: Option<&Person>, how| Happened::Control {
        terminal,
        address: address(),
        moved: ControlMove { from: from.cloned(), to: to.cloned(), how },
    };
    vec![
        Happened::TerminalStarted {
            terminal,
            address: address(),
            by: Some(alice.clone()),
            command: "/bin/sh -c exit 3".into(),
            conversation: None,
            folder: None,
        },
        Happened::Joined { who: alice.clone(), role: Role::Owner, invite: None },
        moved(None, Some(&alice), ControlHow::Attached),
        moved(Some(&alice), None, ControlHow::Ended),
        Happened::TerminalEnded { terminal, address: address(), code: Some(3), by: None },
        Happened::TerminalRemoved { terminal, address: address(), by: Some(alice.clone()) },
        Happened::Left { who: alice },
        Happened::SessionEnded,
    ]
}

/// The terminal `whats` are about, by their first entry.
fn terminal_in(whats: &[Happened]) -> u64 {
    match whats.first() {
        Some(Happened::TerminalStarted { terminal, .. }) => *terminal,
        other => panic!("not a start: {other:?}"),
    }
}

#[tokio::test]
async fn a_history_each_release_wrote_is_read_whole_and_never_moved_aside() {
    for (release, bytes) in [("v0.4.28", V0_4_28), ("v0.4.29", V0_4_29)] {
        let (home, path) = home_with(bytes);
        let h = History::new(Some(&home.0), Events::new(), quiet(), test_clock(0).0);
        h.load();
        written(&h).await;
        let whats = whats(&h, 7);
        assert_eq!(whats, as_released(terminal_in(&whats)), "{release}");
        assert_eq!(files(&home), ["0000000000000007.log"], "{release}: nothing moved aside");
        // In this build's format from now on, holding the same.
        let read = read_file(&path).unwrap();
        assert!(!read.older, "{release}: written again in format {FORMAT}");
        assert_eq!(understood(&read.entries).into_iter().map(|e| e.what).collect::<Vec<_>>(), whats, "{release}");
    }
    // This build's own format isn't written again.
    let (home, path) = home_with(V0_4_29);
    History::new(Some(&home.0), Events::new(), quiet(), test_clock(0).0).load();
    let own = std::fs::read(&path).unwrap();
    let (home, path) = home_with(&own);
    History::new(Some(&home.0), Events::new(), quiet(), test_clock(0).0).load();
    assert_eq!(std::fs::read(&path).unwrap(), own);
}

#[tokio::test]
async fn a_newer_builds_history_is_left_as_it_is_and_never_written_over() {
    let newer = FileFormat { writes: FORMAT + 1, reads: FORMAT + 1..=FORMAT + 1, ..FILE_FORMAT }.frame(b"newer");
    let (home, path) = home_with(&newer);
    let typing = typing_file(&dir(&home.0), 7);
    std::fs::write(&typing, &newer).unwrap();
    let said = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = {
        let said = said.clone();
        Log::to(move |m| said.lock().unwrap().push(m.to_string()))
    };
    let h = History::new(Some(&home.0), Events::new(), log, test_clock(0).0);
    h.load();
    // The session goes on here, and ends.
    h.people(7, "api", vec![(kai(), Role::Editor)]);
    h.session_ended(7);
    written(&h).await;
    assert_eq!((std::fs::read(&path).unwrap(), std::fs::read(&typing).unwrap()), (newer.clone(), newer));
    assert_eq!(files(&home), ["0000000000000007.log", "0000000000000007.typing.log"], "nothing moved aside");
    let said = said.lock().unwrap().join("\n");
    let newer = format!("session #0000000000000007's history file is a later release's (file major {})", FORMAT + 1);
    assert!(said.contains(&newer), "{said}");
}
