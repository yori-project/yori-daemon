//! Which major a holder is reached in: its major file first, then its
//! terminals' records, then legacy; never a major this daemon doesn't
//! speak. And what the daemon says of itself when it reaches one.

use super::*;
use crate::config::{Config, Launch};
use crate::log::Log;
use crate::state::TerminalRecord;
use crate::worktrees::scratch::Scratch;
use std::sync::{Arc, Mutex};

fn record(socket: &str, instance: u64, holder_major: u32) -> TerminalRecord {
    TerminalRecord {
        socket: Some(socket.into()),
        instance,
        terminal: 1,
        name: "pair/1".into(),
        token: crate::holder::sweep::new_token().unwrap(),
        program_session: None,
        cgroup: None,
        session: None,
        seen: Vec::new(),
        turns: 0,
        conversation: None,
        holder_major,
        starter: crate::grant::RecordedStarter::Unnamed,
        ending_by: None,
    }
}

/// A daemon of `version`, and what it logs.
fn logging_daemon(version: &str) -> (Arc<Daemon>, Arc<Mutex<Vec<String>>>) {
    let build = yori_proto::BuildInfo { version: version.into(), ..crate::version::info("aaaaaaaaaaaa") };
    let mut config = Config::new(None, None, build, Launch::InProcess, Vec::new());
    let said = Arc::new(Mutex::new(Vec::new()));
    let into = said.clone();
    config.log = Log::to(move |m| into.lock().unwrap().push(m.to_string()));
    (Daemon::with(config), said)
}

#[tokio::test]
async fn the_major_file_says_the_major_before_any_record_and_neither_is_legacy() {
    let home = Scratch::new();
    let daemon = Daemon::new();
    let socket = home.path().join("4242.sock");
    assert_eq!(daemon.holder_major(&socket).await.unwrap(), LEGACY_MAJOR, "neither");
    daemon.records.lock().unwrap().insert((7, 1), record("4242.sock", 7, 1));
    assert_eq!(daemon.holder_major(&socket).await.unwrap(), 1, "the record");
    // A pid a holder of legacy had, and a holder of this build has now:
    // the legacy holder's record is still there, its major file isn't.
    daemon.records.lock().unwrap().insert((7, 1), record("4242.sock", 7, LEGACY_MAJOR));
    std::fs::write(holder::major_file(&socket), "1\n").unwrap();
    assert_eq!(daemon.holder_major(&socket).await.unwrap(), 1, "the major file");
    // Another holder's record says nothing of this one.
    std::fs::remove_file(holder::major_file(&socket)).unwrap();
    daemon.records.lock().unwrap().clear();
    daemon.records.lock().unwrap().insert((8, 1), record("4343.sock", 8, 1));
    assert_eq!(daemon.holder_major(&socket).await.unwrap(), LEGACY_MAJOR, "another's record");
}

#[tokio::test]
async fn records_that_disagree_on_a_major_are_said_and_the_highest_is_taken() {
    let home = Scratch::new();
    let (daemon, said) = logging_daemon("0.1.2");
    let socket = home.path().join("4242.sock");
    daemon.records.lock().unwrap().insert((7, 1), record("4242.sock", 7, LEGACY_MAJOR));
    daemon.records.lock().unwrap().insert((9, 1), record("4242.sock", 9, 1));
    assert_eq!(daemon.holder_major(&socket).await.unwrap(), 1);
    let said = said.lock().unwrap().join("\n");
    let line = format!("yori: the records of the holder on {} say protocol majors 0 and 1; taking 1", socket.display());
    assert!(said.contains(&line), "{said}");
}

#[tokio::test]
async fn a_major_file_without_a_number_cant_be_told() {
    let home = Scratch::new();
    let socket = home.path().join("4242.sock");
    std::fs::write(holder::major_file(&socket), "one\n").unwrap();
    assert!(Daemon::new().holder_major(&socket).await.is_err());
}

#[test]
fn only_the_majors_this_build_speaks_are_spoken() {
    assert!(spoken(LEGACY_MAJOR) && spoken(1));
    assert!(!spoken(2) && !spoken(256 + 1));
}

#[test]
fn a_daemon_says_its_release_to_a_holder_of_major_one_and_its_whole_version_to_legacy() {
    let (daemon, _) = logging_daemon("0.1.2+a1b2c3d.local");
    let approach = daemon.approach();
    assert_eq!(approach.hello.release, "0.1.2");
    assert_eq!(approach.version, "0.1.2+a1b2c3d.local");
}
