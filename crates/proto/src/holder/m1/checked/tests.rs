use super::*;
use crate::holder::m1::{Received, decode_from_holder, decode_to_holder, encode_from_holder, encode_to_holder};
use prost::Message as _;

fn launch() -> (own::Spawn, own::CheckedSpawn) {
    let spawn = own::Spawn {
        id: 1,
        name: "work/1".into(),
        command: "agent".into(),
        argv: vec!["/usr/bin/agent".into(), "private-parent-sentinel".into()],
        cwd: "/work".into(),
        env: vec![("PRIVATE".into(), "private-environment-sentinel".into())],
        cols: 80,
        rows: 24,
    };
    let checks = own::CheckedSpawn {
        source: own::SourceProcessCheck {
            session: 1,
            session_started: 2,
            group: 1,
            started: 2,
            image: own::Fingerprint::read(&[1; 32]).unwrap(),
        },
        directory: own::DirectoryIdentity { device: 3, inode: 4 },
        command: own::InstalledCommandCheck {
            device: 3,
            inode: 5,
            length: 6,
            modified: (7, 8),
            changed: (9, 10),
            mode: 0o100755,
        },
        fork_observation: None,
        handover: Some(own::HandoverOrigin { caller: 9, source: own::Fingerprint::read(&[2; 32]).unwrap() }),
    };
    (spawn, checks)
}

fn paste() -> own::CheckedPaste {
    own::CheckedPaste {
        request: 9,
        terminal: 1,
        origin: launch().1.handover.unwrap(),
        launch: own::Fingerprint::read(&[3; 32]).unwrap(),
        observed_output: 12,
        brief: ReviewedBrief::new("private-brief-sentinel λ\nstep".into()).unwrap(),
    }
}

#[test]
fn checked_holder_operations_and_separate_receipts_roundtrip() {
    let (spawn, checks) = launch();
    for request in [
        ToHolder::SpawnChecked { spawn, checks: Box::new(checks) },
        ToHolder::CheckedPaste(paste()),
        ToHolder::CancelCheckedPaste { request: 9, caller: 9 },
    ] {
        assert_eq!(decode_to_holder(&encode_to_holder(request.clone())).unwrap(), Received::Message(request));
    }
    for result in [
        own::PasteResult::Complete { bytes_written: 20 },
        own::PasteResult::Refused(Refusal::TargetUnavailable),
        own::PasteResult::Incomplete { bytes_written: Some(0) },
        own::PasteResult::Incomplete { bytes_written: None },
    ] {
        let reply = FromHolder::CheckedPasted { request: 9, result };
        assert_eq!(decode_from_holder(&encode_from_holder(reply.clone())).unwrap(), Received::Message(reply));
    }
}

#[test]
fn checked_spawn_diagnostics_redact_nested_argv_and_environment() {
    let (spawn, checks) = launch();
    assert_eq!(format!("{spawn:?}"), "Spawn([redacted])");
    let request = ToHolder::SpawnChecked { spawn: spawn.clone(), checks: Box::new(checks.clone()) };
    let raw = spawn_to(spawn, checks);
    assert_eq!(format!("{raw:?}"), "CheckedSpawn([redacted])");
    assert_eq!(format!("{:?}", raw.spawn.as_ref().unwrap()), "Spawn([redacted])");
    let envelope = wire::ToHolder { message: Some(wire::to_holder::Message::CheckedSpawn(raw)) };
    for diagnostic in [format!("{request:?}"), format!("{envelope:?}")] {
        assert!(!diagnostic.contains("private-parent-sentinel"));
        assert!(!diagnostic.contains("private-environment-sentinel"));
    }
}

#[test]
fn malformed_raw_brief_never_appears_in_errors_or_nested_debug() {
    let mut raw = paste_to(paste());
    raw.brief.push('\u{1b}');
    assert_eq!(format!("{raw:?}"), "CheckedPaste([redacted])");
    let envelope = wire::ToHolder { message: Some(wire::to_holder::Message::CheckedPaste(raw)) };
    assert!(!format!("{envelope:?}").contains("private-brief-sentinel"));
    let read = decode_to_holder(&envelope.encode_to_vec()).unwrap();
    assert_eq!(read, Received::Refused("invalid checked holder request".into()));
}

#[test]
fn malformed_identity_and_substitution_are_not_accepted() {
    let (spawn, checks) = launch();
    let valid = spawn_to(spawn, checks);
    let mut bad_hash = valid.clone();
    bad_hash.source.as_mut().unwrap().image.pop();
    let mut relative = valid.clone();
    relative.spawn.as_mut().unwrap().argv.as_mut().unwrap().args[0] = b"agent".to_vec();
    let mut bad_clock = valid.clone();
    bad_clock.command.as_mut().unwrap().modified_nanos = 1_000_000_000;
    for raw in [bad_hash, relative, bad_clock] {
        let envelope = wire::ToHolder { message: Some(wire::to_holder::Message::CheckedSpawn(raw)) };
        assert!(matches!(decode_to_holder(&envelope.encode_to_vec()).unwrap(), Received::Refused(_)));
    }
}
