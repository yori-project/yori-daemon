use super::*;
use crate::grant::{Grant, MadeFrom, Peer, RecordedStarter};
use crate::link::{Link, Speaks};
use crate::terminal::{FirstScreen, InHolder, Person, Place, Who};
use std::sync::Arc;
use tokio::sync::{mpsc, watch};
use yori_proto::{
    Role,
    agent_handover::{Fingerprint, ReviewedBrief},
    holder::{ToHolder, checked::HandoverOrigin},
};

fn fixture() -> (Arc<Terminal>, Conn, mpsc::UnboundedReceiver<ToHolder>) {
    let (link, outbox) = Link::to_outbox(Speaks::One);
    let terminal = Terminal::new(
        Place { session: 1, session_name: "work".into(), id: 2, number: 1, name: None },
        RecordedStarter::Unnamed,
        "stand-in".into(),
        InHolder { link, id: 3 },
        FirstScreen { screen: yori_vt::Screen::new(80, 24).unwrap(), applied: 0, approximate: None },
    );
    terminal.output(0, b"\x1b[?2004h");
    let conn = Conn {
        id: 7,
        checked_paste: Arc::default(),
        changing_keys: Arc::default(),
        name: "desk".into(),
        capabilities: Arc::new([]),
        grant: Grant::Machine,
        peer: Peer::ThisMachine,
        out: mpsc::channel(4).0,
        channels: Arc::default(),
        handed_over: Arc::default(),
        subscription: Arc::default(),
        hangup: Arc::new(watch::channel(None).0),
        flushes: Arc::default(),
        looking: Arc::default(),
        caller: MadeFrom::Outside,
    };
    (terminal, conn, outbox)
}

fn paste() -> CheckedPaste {
    CheckedPaste {
        request: 9,
        terminal: 3,
        origin: HandoverOrigin { caller: 7, source: Fingerprint::read(&[1; 32]).unwrap() },
        launch: Fingerprint::read(&[2; 32]).unwrap(),
        observed_output: 0,
        brief: ReviewedBrief::new("brief".into()).unwrap(),
    }
}

#[test]
fn attachment_driver_and_live_watch_authority_are_required_without_stealing_lead() {
    let (terminal, conn, mut outbox) = fixture();
    assert!(matches!(terminal.commit_handover_paste(&conn, paste()), Err(Refusal::InputUnavailable)));
    let who = Who { name: "desk".into(), fingerprint: None, role: Role::Owner, person: Person::Owner };
    terminal.watch(7, who.clone(), Person::Owner, None, 80, 24, None).unwrap();
    terminal.state.lock().unwrap().driver = None;
    assert!(matches!(terminal.commit_handover_paste(&conn, paste()), Err(Refusal::InputUnavailable)));
    terminal.state.lock().unwrap().driver = Some(7);
    terminal.state.lock().unwrap().watchers.get_mut(&7).unwrap().who.role = Role::Viewer;
    assert!(matches!(terminal.commit_handover_paste(&conn, paste()), Err(Refusal::InputUnavailable)));
    terminal.state.lock().unwrap().watchers.get_mut(&7).unwrap().who.role = Role::Owner;
    terminal.watch(8, who, Person::Owner, None, 80, 24, None).unwrap();
    terminal.state.lock().unwrap().driver = Some(8);
    let (_flight, _reply) = terminal.commit_handover_paste(&conn, paste()).unwrap();
    assert_eq!(terminal.state.lock().unwrap().driver, Some(8), "same-person paste does not steal lead");
    let mut checked = None;
    while let Ok(message) = outbox.try_recv() {
        if let ToHolder::CheckedPaste(paste) = message {
            checked = Some(paste);
        }
    }
    assert_eq!(checked.unwrap().observed_output, b"\x1b[?2004h".len() as u64);
}

#[test]
fn unknown_or_disabled_observed_mode_refuses_before_holder_dispatch() {
    let (terminal, conn, mut outbox) = fixture();
    let who = Who { name: "desk".into(), fingerprint: None, role: Role::Owner, person: Person::Owner };
    terminal.watch(7, who, Person::Owner, None, 80, 24, None).unwrap();
    terminal.output(terminal.applied(), b"\x1b[?2004l");
    assert!(matches!(terminal.commit_handover_paste(&conn, paste()), Err(Refusal::InputUnavailable)));
    while let Ok(message) = outbox.try_recv() {
        assert!(!matches!(message, ToHolder::CheckedPaste(_)));
    }
}
