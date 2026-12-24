use super::*;
use crate::holder::m1::{Received, decode_to_holder, encode_to_holder};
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
        fork_observation: Some(own::Fingerprint::read(&[2; 32]).unwrap()),
    };
    (spawn, checks)
}

#[test]
fn checked_spawn_roundtrips() {
    let (spawn, checks) = launch();
    let request = ToHolder::SpawnChecked { spawn, checks: Box::new(checks) };
    assert_eq!(decode_to_holder(&encode_to_holder(request.clone())).unwrap(), Received::Message(request));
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
