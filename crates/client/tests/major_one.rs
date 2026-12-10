//! The client in major 1, against a real daemon: sessions and terminals
//! said in major 1 reach the same daemon, and the same terminals, as a
//! legacy client's. Clients offer legacy until major 1 carries every
//! message they send, so these connect through the crate's seam for tests.

use crate::support;

mod access;

use support::{Machine, Pane, find, until_listed, within};
use yori_client::{Client, Error, Event, Size, StartTerminal, Started, TerminalId, TerminalState};

const SIZE: Size = Size { cols: 80, rows: 24 };

/// A client called `name` that offers major 1 and is greeted in it.
async fn in_major_one(m: &Machine, name: &str) -> Client {
    let connecting = Client::connect_in_major_one_for_tests(m.options(name));
    within("connecting in major 1", connecting).await.expect("connected in major 1")
}

async fn start(client: &Client, argv: &[&str]) -> Started {
    within("starting a terminal", client.start(starting(argv))).await.expect("started")
}

/// `argv` in a session of its own.
fn starting(argv: &[&str]) -> StartTerminal {
    StartTerminal {
        session: None,
        folder: None,
        command: Some(argv.iter().map(|a| a.to_string()).collect()),
        size: SIZE,
        keep: Some(false),
        conversation: None,
    }
}

async fn attach(client: &Client, terminal: &yori_client::TerminalId) -> Pane {
    Pane::new(within("attaching", client.attach(terminal, SIZE)).await.expect("attached"), SIZE)
}

#[tokio::test]
async fn a_client_in_major_one_starts_lists_drives_and_ends_terminals_beside_a_legacy_one() {
    let m = Machine::new();
    let legacy = m.connect("alice").await;
    let one = in_major_one(&m, "alice").await;
    let started = start(&one, &["/bin/cat"]).await;
    // Listed to both, each in its own major.
    for client in [&one, &legacy] {
        let mut list = client.sessions().await.unwrap();
        let running =
            |s: &[yori_client::Session]| find(s, &started.terminal).is_some_and(|t| t.state == TerminalState::Running);
        until_listed(&mut list, "the terminal to be listed running", running).await;
    }
    // Attached in major 1: the size, the redraw, who drives; keys reach
    // the program, and the legacy client watching sees its output.
    let mut pane = attach(&one, &started.terminal).await;
    pane.until("the redraw", |e| matches!(e, Event::Redraw(_))).await;
    pane.until("driving", |e| matches!(e, Event::Driver(Some(d)) if d.is_you)).await;
    let mut watching = attach(&legacy, &started.terminal).await;
    pane.attachment.input("said in major one\r").unwrap();
    pane.until_shows("said in major one").await;
    watching.until_shows("said in major one").await;
    // Resized by its driver: everyone hears the new size.
    pane.attachment.resize(Size::new(100, 30)).unwrap();
    watching.until("the new size", |e| matches!(e, Event::Size { cols: 100, rows: 30 })).await;
    // Ended in major 1: its program and both attachments end.
    within("ending", one.end(&started.terminal)).await.expect("ended");
    pane.until("the exit", |e| matches!(e, Event::Exited(_))).await;
    watching.until("the exit", |e| matches!(e, Event::Exited(_))).await;
}

#[tokio::test]
async fn the_daemons_build_is_the_same_in_either_major() {
    let m = Machine::new();
    let legacy = m.connect("alice").await;
    let one = in_major_one(&m, "alice").await;
    let in_legacy = within("the build in legacy", legacy.version()).await.unwrap();
    let in_one = within("the build in major 1", one.version()).await.unwrap();
    assert_eq!(in_legacy, in_one, "legacy and major 1 say it alike");
    assert!(!in_one.release.contains('+'), "{in_one}: the release alone");
}

#[tokio::test]
async fn a_request_major_one_doesnt_carry_yet_is_an_error_here_and_never_sent() {
    let m = Machine::new();
    let one = in_major_one(&m, "alice").await;
    let asked = within("how the last update went", one.last_update()).await;
    assert!(matches!(&asked, Err(Error::NotAnswered(why)) if why.contains("major 1")), "{asked:?}");
    // The connection is still there, and still answers what it carries.
    let started = start(&one, &["/bin/cat"]).await;
    let mut list = one.sessions().await.unwrap();
    until_listed(&mut list, "the terminal to be listed", |s| find(s, &started.terminal).is_some()).await;
}

/// Whether `session` lists the terminal `terminal`.
fn lists(sessions: &[yori_client::Session], session: &yori_client::SessionId, terminal: &TerminalId) -> bool {
    sessions.iter().any(|s| s.id == *session && s.terminals.iter().any(|t| t.id == *terminal))
}

/// A change major 1 doesn't carry yet (a terminal taken to a private
/// session, as its owner is told it) comes as an event without one: the
/// client reads it as missed and takes a fresh snapshot at once, so its
/// listing has the terminal in its new session and no longer in its old,
/// though nothing comes after it.
#[tokio::test]
async fn a_change_major_one_doesnt_carry_yet_brings_a_fresh_snapshot_at_once() {
    let m = Machine::new();
    let legacy = m.connect("alice").await;
    let one = in_major_one(&m, "alice").await;
    let started = start(&legacy, &["/bin/cat"]).await;
    // Shared with another person, and not its session's only terminal, so
    // it can be moved to a session of its own.
    let _bobs = support::member::joined_as_editor(&m, &legacy, &started.session, "bob").await;
    let beside = StartTerminal { session: Some(started.session.clone()), ..starting(&["/bin/cat"]) };
    within("starting another", legacy.start(beside)).await.expect("started");
    let mut list = one.sessions().await.unwrap();
    until_listed(&mut list, "the terminal", |s| lists(s, &started.session, &started.terminal)).await;
    let private = within("moving it", legacy.move_to_private(&started.terminal)).await.expect("moved");
    until_listed(&mut list, "the terminal in its new session alone", |s| {
        lists(s, &private, &started.terminal) && !lists(s, &started.session, &started.terminal)
    })
    .await;
}
