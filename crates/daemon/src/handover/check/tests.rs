//! Each reason a successor is refused, in its words, every one named at
//! once; and what never refuses one: its release, a holder running no
//! terminals.

use super::{FileFound, HolderMajor, RunningHolder, refused};
use std::path::PathBuf;
use yori_proto::keeping::OnDisk;
use yori_proto::{FileReading, Successor};

/// A successor of `release` speaking legacy's and major 1's holders and
/// reading `sessions` in file majors 5 to 16, knowing `pins`.
fn successor(release: &str) -> Successor {
    let sessions = FileReading { kind: "sessions".into(), majors: (5..=16).collect(), features: vec!["pins".into()] };
    Successor {
        release: release.into(),
        build: "0123456789ab".into(),
        protocol_majors: vec![0, 1],
        holder_majors: vec![0, 1],
        files: vec![sessions],
    }
}

fn holder(major: u32, terminals: &[&str]) -> RunningHolder {
    RunningHolder { major: HolderMajor::Told(major), terminals: terminals.iter().map(|t| t.to_string()).collect() }
}

fn file(kind: &str, major: u32, required: &[&str]) -> FileFound {
    let required = required.iter().map(|r| r.to_string()).collect();
    FileFound {
        path: PathBuf::from(format!("/home/{kind}.state")),
        kind: kind.into(),
        on_disk: OnDisk { major, required },
    }
}

#[test]
fn a_successor_that_speaks_and_reads_everything_takes_over_whatever_its_release() {
    let holders = [holder(0, &["web/1"]), holder(1, &["api/1", "api/2"])];
    let files = [file("sessions", 5, &[]), file("sessions", 16, &["pins"])];
    for release in ["0.0.1", "0.1.2", "9.0.0"] {
        assert_eq!(refused(&successor(release), &holders, &files), None, "{release}");
    }
}

#[test]
fn a_holder_of_a_major_it_doesnt_speak_is_named_by_its_terminals() {
    let holders = [holder(2, &["api/1", "api/2"]), holder(300, &["web/1"])];
    assert_eq!(
        refused(&successor("0.1.2"), &holders, &[]).as_deref(),
        Some(
            "0.1.2 (build 0123456789ab) can't take over: a holder of protocol major 2, which it doesn't speak, runs \
             api/1, api/2: end them first; a holder of protocol major 300, which it doesn't speak, runs web/1: end \
             them first"
        )
    );
}

/// Its terminals all ended, nothing is lost with it.
#[test]
fn a_holder_running_no_terminals_never_refuses() {
    assert_eq!(refused(&successor("0.1.2"), &[holder(2, &[])], &[]), None);
}

#[test]
fn a_file_in_a_major_it_doesnt_read_or_of_a_kind_it_doesnt_know_is_named() {
    let files = [file("sessions", 17, &[]), file("sessions", 4, &[]), file("history", 1, &[])];
    assert_eq!(
        refused(&successor("0.1.2"), &[], &files).as_deref(),
        Some(
            "0.1.2 (build 0123456789ab) can't take over: /home/sessions.state (sessions file) is in file major 17, \
             which it doesn't read; /home/sessions.state (sessions file) is in file major 4, which it doesn't read; \
             /home/history.state (history file) is in file major 1, which it doesn't read"
        )
    );
}

#[test]
fn a_file_needing_features_it_lacks_is_named_with_them() {
    let files = [file("sessions", 16, &["pins", "inks", "lamps"])];
    assert_eq!(
        refused(&successor("0.1.2"), &[], &files).as_deref(),
        Some(
            "0.1.2 (build 0123456789ab) can't take over: /home/sessions.state (sessions file) needs features it lacks: inks, \
             lamps"
        )
    );
}

#[test]
fn every_reason_is_named_at_once() {
    let why = refused(&successor("0.1.2"), &[holder(2, &["api/1"])], &[file("sessions", 17, &[])]).unwrap();
    assert!(why.contains("runs api/1") && why.contains("file major 17"), "{why}");
}

/// A holder that doesn't answer, whose major file can't be read: its
/// terminals can't be known to reach the successor.
#[test]
fn a_holder_whose_major_cant_be_told_is_named_unless_it_runs_nothing() {
    let untold = |terminals: &[&str]| RunningHolder {
        major: HolderMajor::Untold { socket: PathBuf::from("/home/holders/7.sock"), why: "holds no major".into() },
        terminals: terminals.iter().map(|t| t.to_string()).collect(),
    };
    assert_eq!(refused(&successor("0.1.2"), &[untold(&[])], &[]), None);
    assert_eq!(
        refused(&successor("0.1.2"), &[untold(&["web/1"])], &[]).as_deref(),
        Some(
            "0.1.2 (build 0123456789ab) can't take over: the holder on /home/holders/7.sock, whose protocol major \
             can't be told (holds no major), runs web/1: end them first"
        )
    );
}
