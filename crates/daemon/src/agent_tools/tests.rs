use super::*;
use crate::Grant;
use std::sync::Arc;
use tokio::sync::watch;
use yori_proto::Role;
use yori_proto::agent_tools::{OpenChanges, OpenFile};

fn conn(id: u64, grant: Grant, peer: Peer) -> (Conn, mpsc::Receiver<(u16, ServerMsg)>) {
    let (out, told) = mpsc::channel(64);
    let conn = Conn {
        checked_paste: Arc::default(),
        id,
        changing_keys: Arc::default(),
        name: "a test's".into(),
        capabilities: Arc::new([capability::AGENT_TOOLS.into()]),
        grant,
        peer,
        out,
        channels: Arc::default(),
        handed_over: Arc::default(),
        subscription: Arc::default(),
        hangup: Arc::new(watch::channel(None).0),
        flushes: Arc::default(),
        looking: Arc::default(),
        caller: MadeFrom::Outside,
    };
    (conn, told)
}

fn changes() -> OpenInApp {
    OpenInApp::Changes(OpenChanges { folder: "/".into(), ..Default::default() })
}

fn canonical_sh() -> String {
    std::fs::canonicalize("/bin/sh").unwrap().to_string_lossy().into_owned()
}

#[tokio::test]
async fn network_members_and_ended_callers_are_refused_before_broadcast() {
    let d = Daemon::new();
    let key = yori_net::DeviceKey::generate().unwrap().public();
    let (mut who, _) = conn(1, Grant::Machine, Peer::Key { key, network: true });
    let refused = ServerMsg::Refused { id: 1, refusal: Refusal::NotAllowed };
    assert_eq!(d.open_in_app(&who, 1, changes()).await.unwrap(), refused);
    who.peer = Peer::ThisMachine;
    who.grant = Grant::sessions([(1, Role::Owner)]);
    assert_eq!(d.watch_app_actions(&who, 1), refused);
    assert_eq!(d.open_in_app(&who, 1, changes()).await.unwrap(), refused);
    who.grant = Grant::Machine;
    for terminal in [None, Some(9)] {
        who.caller = MadeFrom::Terminal(terminal);
        assert_eq!(
            d.open_in_app(&who, 1, changes()).await.unwrap(),
            ServerMsg::Refused { id: 1, refusal: Refusal::Ended }
        );
    }
}

#[tokio::test]
async fn full_listener_drops_without_missing_and_a_late_listener_has_no_backlog() {
    let d = Daemon::new();
    let (who, _rx) = conn(1, Grant::Machine, Peer::ThisMachine);
    let (late, mut rx) = conn(2, Grant::Machine, Peer::ThisMachine);
    let (wake, _) = d.events.subscribe(1, Grant::Machine, None, None);
    assert_eq!(d.watch_app_actions(&who, 1), ServerMsg::Done { id: 1 });
    let hold = who.out.reserve_many(who.out.max_capacity()).await.unwrap();
    for _ in 0..QUEUE + 1 {
        d.open_in_app(&who, 1, changes()).await.unwrap();
    }
    assert_eq!(d.open_in_app(&who, 1, changes()).await.unwrap(), ServerMsg::OpenedInApp { id: 1, delivered_to: 0 });
    assert_eq!(d.events.next(1, &wake), crate::events::Next::Wait);
    assert_eq!(d.watch_app_actions(&late, 1), ServerMsg::Done { id: 1 });
    let target = OpenInApp::File(OpenFile { path: "/bin/sh".into(), ..Default::default() });
    let expected = OpenInApp::File(OpenFile { path: canonical_sh(), ..Default::default() });
    assert_eq!(d.open_in_app(&who, 2, target).await.unwrap(), ServerMsg::OpenedInApp { id: 2, delivered_to: 1 });
    assert_eq!(rx.recv().await, Some((0, ServerMsg::OpenAsked(OpenAsked { terminal_id: None, target: expected }))));
    drop(hold);
}

#[test]
fn bad_paths_positions_and_wrong_file_kinds_are_never_sent() {
    for path in ["", "relative", "/bad\0path", &"/".repeat(MAX_PATH + 1)] {
        assert!(validate(&OpenInApp::File(OpenFile { path: path.into(), ..Default::default() })).is_err());
        assert!(
            validate(&OpenInApp::Changes(OpenChanges {
                folder: "/".into(),
                file: Some(path.into()),
                ..Default::default()
            }))
            .is_err()
        );
    }
    for (line, end_line, column) in
        [(Some(0), None, None), (Some(2), Some(1), None), (None, Some(3), None), (None, None, Some(0))]
    {
        assert!(
            validate(&OpenInApp::File(OpenFile {
                path: "/bin/sh".into(),
                line,
                end_line,
                column,
                ..Default::default()
            }))
            .is_err()
        );
    }
    assert!(existing(OpenInApp::File(OpenFile { path: "/".into(), ..Default::default() })).is_err());
    assert!(existing(OpenInApp::Changes(OpenChanges { folder: "/bin/sh".into(), ..Default::default() })).is_err());
}

#[tokio::test]
async fn a_queued_open_is_withheld_when_its_starter_loses_ownership() {
    let d = Daemon::new();
    let key = yori_net::DeviceKey::generate().unwrap().public();
    d.identity.change(|t| t.add_device(key, "desk", yori_net::trust::Added::Pair, 0).map(|_| ())).unwrap();
    let (starter, _rx) = conn(1, Grant::Machine, Peer::Key { key, network: false });
    let (app, mut heard) = conn(2, Grant::Machine, Peer::ThisMachine);
    assert_eq!(d.watch_app_actions(&app, 1), ServerMsg::Done { id: 1 });
    let hold = app.out.reserve_many(app.out.max_capacity()).await.unwrap();
    let accepted = ServerMsg::OpenedInApp { id: 2, delivered_to: 1 };
    assert_eq!(d.open_in_app(&starter, 2, changes()).await.unwrap(), accepted);
    d.identity.change(|t| t.untrust(&key, None).map(|_| ())).unwrap();
    let target = OpenInApp::File(OpenFile { path: "/bin/sh".into(), ..Default::default() });
    let expected = OpenInApp::File(OpenFile { path: canonical_sh(), ..Default::default() });
    assert_eq!(d.open_in_app(&app, 2, target).await.unwrap(), accepted);
    drop(hold);
    assert_eq!(heard.recv().await, Some((0, ServerMsg::OpenAsked(OpenAsked { terminal_id: None, target: expected }))));
}

#[tokio::test]
async fn a_paired_owner_can_listen_but_cannot_send_and_revocation_takes_effect_immediately() {
    let d = Daemon::new();
    let key = yori_net::DeviceKey::generate().unwrap().public();
    d.identity.change(|t| t.add_device(key, "desk", yori_net::trust::Added::Pair, 0).map(|_| ())).unwrap();
    let (remote, mut heard) = conn(1, Grant::Machine, Peer::Key { key, network: true });
    let (local, _local) = conn(2, Grant::Machine, Peer::ThisMachine);
    let refused = ServerMsg::Refused { id: 1, refusal: Refusal::NotAllowed };
    assert_eq!(d.watch_app_actions(&remote, 1), ServerMsg::Done { id: 1 });
    assert_eq!(d.open_in_app(&remote, 1, changes()).await.unwrap(), refused);
    assert_eq!(d.open_in_app(&local, 2, changes()).await.unwrap(), ServerMsg::OpenedInApp { id: 2, delivered_to: 1 });
    assert_eq!(heard.recv().await, Some((0, ServerMsg::OpenAsked(OpenAsked { terminal_id: None, target: changes() }))));
    d.identity.change(|t| t.untrust(&key, None).map(|_| ())).unwrap();
    assert_eq!(d.open_in_app(&local, 3, changes()).await.unwrap(), ServerMsg::OpenedInApp { id: 3, delivered_to: 0 });
    let (starter, _rx) = conn(3, Grant::Machine, Peer::Key { key, network: false });
    assert_eq!(d.open_in_app(&starter, 1, changes()).await.unwrap(), refused);
}

#[tokio::test]
async fn an_exhausted_machine_refuses_the_open_as_busy() {
    let d = Daemon::new();
    let (who, _rx) = conn(1, Grant::Machine, Peer::ThisMachine);
    // Use one instant beyond the request so no credit accrues while the test is descheduled.
    let later = Instant::now() + std::time::Duration::from_secs(60);
    {
        let mut limits = d.app_actions.limits.lock().unwrap();
        for _ in 0..16 {
            assert!(limits.take(None, later));
        }
    }
    assert_eq!(d.open_in_app(&who, 7, changes()).await.unwrap(), ServerMsg::Refused { id: 7, refusal: Refusal::Busy });
}

#[test]
fn dot_dot_and_symlink_paths_are_canonicalized_before_delivery() {
    let dir = std::env::temp_dir().join(format!("yori-agent-tools-canon-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let file = dir.join("notes.rs");
    std::fs::write(&file, "fn main() {}\n").unwrap();
    let link = dir.join("alias.rs");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&file, &link).unwrap();

    let canonical_dir = std::fs::canonicalize(&dir).unwrap();
    let canonical_file = std::fs::canonicalize(&file).unwrap();

    let dot_dot_file = sub.join("../notes.rs").to_string_lossy().into_owned();
    let OpenInApp::File(resolved_file) =
        existing(OpenInApp::File(OpenFile { path: dot_dot_file, ..Default::default() })).unwrap()
    else {
        panic!("expected File");
    };
    assert_eq!(resolved_file.path, canonical_file.to_string_lossy());

    #[cfg(unix)]
    {
        let OpenInApp::File(resolved_link) =
            existing(OpenInApp::File(OpenFile { path: link.to_string_lossy().into_owned(), ..Default::default() }))
                .unwrap()
        else {
            panic!("expected File");
        };
        assert_eq!(resolved_link.path, canonical_file.to_string_lossy());
    }

    let deleted = sub.join("../gone.rs").to_string_lossy().into_owned();
    let OpenInApp::Changes(resolved_changes) = existing(OpenInApp::Changes(OpenChanges {
        folder: sub.join("..").to_string_lossy().into_owned(),
        file: Some(deleted),
        ..Default::default()
    }))
    .unwrap() else {
        panic!("expected Changes");
    };
    assert_eq!(resolved_changes.folder, canonical_dir.to_string_lossy());
    assert_eq!(resolved_changes.file.as_deref(), Some(canonical_dir.join("gone.rs").to_string_lossy().as_ref()));
    let _ = std::fs::remove_dir_all(&dir);
}
