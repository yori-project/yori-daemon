//! The client's contract: what the app may rely on. Every
//! test runs against a real daemon in a scratch home, through the crate's
//! public interface only, so a protocol change inside the crate is proved
//! by the same tests: written on protocol 3, they run on version
//! 4, with what version 4 adds (sessions of several terminals,
//! events, exited terminals listed until removed, keeping, handing over,
//! leaving, presence per terminal), and on version 5 (`keep` left to the
//! daemon's setting, members' fingerprints, which the local socket's members
//! have none of). Where daemons differ, a test asks `can(Feature)`, as the app
//! does. No sleeps: every wait is for a condition, with a timeout. And on
//! version 6, another machine over loopback QUIC (`connect_to`), with the same
//! interface.

use crate::support;

use support::{Machine, Pane, Seen, eventually, find, holds, until_listed, within};
use yori_client::{
    Client, Error, Event, Feature, MachineState, PairWith, PairingEvent, Size, StartTerminal, Started, TerminalId,
    TerminalState,
};

const SIZE: Size = Size { cols: 80, rows: 24 };

/// Start `argv` in a session of its own.
async fn start(client: &Client, argv: &[&str]) -> Started {
    let what = StartTerminal {
        session: None,
        folder: None,
        command: Some(argv.iter().map(|a| a.to_string()).collect()),
        size: SIZE,
        keep: Some(false),
        conversation: None,
    };
    within("starting a terminal", client.start(what)).await.expect("started")
}

async fn attach(client: &Client, terminal: &TerminalId) -> Pane {
    let attachment = within("attaching", client.attach(terminal, SIZE)).await.expect("attached");
    Pane::new(attachment, SIZE)
}

/// Wait until `pane` is told who drives, and say whether it's itself.
async fn until_driver(pane: &mut Pane, you: Option<bool>) {
    let what = format!("the driver to be {you:?} (you?)");
    pane.until(&what, |e| matches!(e, Event::Driver(d) if d.as_ref().map(|m| m.is_you) == you)).await;
}

/// [`until_driver`], unless the last it was told of who drives (taken in
/// already, while waiting for something else) says so.
async fn driver_is(pane: &mut Pane, you: Option<bool>) {
    let last = pane.seen.iter().rev().find_map(|s| match s {
        Seen::Other(Event::Driver(d)) => Some(d.as_ref().map(|m| m.is_you)),
        _ => None,
    });
    if last == Some(you) {
        return;
    }
    until_driver(pane, you).await;
}

/// Another terminal in `first`'s session, in no pane yet.
async fn third_terminal(client: &Client, first: &Started) -> TerminalId {
    let what = StartTerminal {
        session: Some(first.session.clone()),
        folder: None,
        command: Some(vec!["/bin/cat".into()]),
        size: SIZE,
        keep: Some(false),
        conversation: None,
    };
    within("starting another", client.start(what)).await.unwrap().terminal
}

/// Another person (D26: every client of `m`'s own socket is its owner,
/// one person): `name`, at a machine of their own, an editor of `session`
/// on `m` by a key code `owner` makes, both saying yes, reaching `m`
/// across loopback. Their machine (kept for the test) and their client of
/// `m`.
async fn member(m: &Machine, owner: &Client, session: &yori_client::SessionId, name: &str) -> (Machine, Client) {
    use yori_client::{InviteEvent, Role};
    let home = Machine::new();
    let local = home.connect(name).await;
    let ten = std::time::Duration::from_secs(600);
    let mut invitation =
        within("inviting", owner.invite(session, Role::Editor, ten, yori_client::JoinFrom::Networks)).await.unwrap();
    let net: serde_json::Value = serde_json::from_str(&m.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("it listens").to_string();
    let joining = within("joining", local.join(invitation.code(), &at, Some(name))).await.unwrap();
    let Some(InviteEvent::JoinRequest { join, .. }) = within("asked", invitation.next()).await else {
        panic!("the owner wasn't asked")
    };
    invitation.confirm(join, true).unwrap();
    let joined = within("joined", joining.confirm(true)).await.unwrap();
    let client =
        within("reaching it", Client::connect_to_with(home.options(name), &joined.machine.name)).await.unwrap();
    (home, client)
}

fn running(sessions: &[yori_client::Session], id: &TerminalId) -> bool {
    find(sessions, id).is_some_and(|t| t.state == TerminalState::Running)
}

#[tokio::test]
async fn connecting_starts_the_daemon_and_a_second_client_reaches_the_same_one() {
    let m = Machine::new();
    assert_eq!(m.daemon(), None, "nothing runs yet");
    let alice = m.connect("alice").await;
    let daemon = m.daemon().expect("connecting started a daemon");
    let bob = m.connect("bob").await;
    assert_eq!(m.daemon(), Some(daemon), "the second client reached the same daemon");
    let started = start(&alice, &["/bin/cat"]).await;
    // Changes made elsewhere reach a session list at once, as events.
    let mut list = bob.sessions().await.unwrap();
    until_listed(&mut list, "bob to see alice's terminal", |s| running(s, &started.terminal)).await;
}

#[tokio::test]
async fn a_started_terminal_is_listed_running_in_its_session() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    let mut list = client.sessions().await.unwrap();
    assert!(list.now().is_empty(), "{:?}", list.now());
    let started = start(&client, &["/bin/cat"]).await;
    let sessions = until_listed(&mut list, "the terminal to be listed", |s| find(s, &started.terminal).is_some()).await;
    let terminal = find(&sessions, &started.terminal).unwrap();
    assert_eq!(terminal.state, TerminalState::Running);
    assert_eq!(terminal.session, started.session);
    assert_eq!(terminal.size, SIZE);
    assert!(terminal.command.contains("cat"), "{terminal:?}");
    let session = sessions.iter().find(|s| s.id == started.session).expect("its session is listed");
    assert!(session.terminals.iter().any(|t| t.id == started.terminal), "{session:?}");
}

/// A terminal's agent status and who started it are in
/// the session list, attaching nothing, as the daemon keeps them.
#[tokio::test]
async fn a_terminals_agent_status_and_who_started_it_are_listed_without_attaching() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    assert!(client.can(Feature::AgentList));
    let mut list = client.sessions().await.unwrap();
    // "Run the tests", base64'd.
    let report = r"printf '\033]7501;state=working:app=cargo:title=UnVuIHRoZSB0ZXN0cw==\033\\'; exec cat";
    let started = start(&client, &["/bin/sh", "-c", report]).await;
    let sessions = until_listed(&mut list, "its agent status", |s| {
        find(s, &started.terminal).and_then(|t| t.agent.as_ref()).is_some()
    })
    .await;
    let terminal = find(&sessions, &started.terminal).unwrap();
    let agent = terminal.agent.as_ref().unwrap();
    assert_eq!(
        (agent.state, agent.app.as_deref(), agent.title.as_deref(), agent.turn),
        (yori_client::AgentState::Working, Some("cargo"), Some("Run the tests"), 0)
    );
    assert!(agent.held() < std::time::Duration::from_secs(30));
    let by = terminal.started_by.as_ref().expect("who started it");
    assert_eq!((by.name.as_str(), by.is_you), ("alice", true));
}

#[tokio::test]
async fn attaching_shows_the_screen_and_typing_reaches_the_program() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    let started = start(&client, &["/bin/cat"]).await;
    let mut pane = attach(&client, &started.terminal).await;
    // The size comes before the redraw, so the screen is ready for it.
    pane.until("the redraw", |e| matches!(e, Event::Redraw(_))).await;
    assert_eq!(pane.seen.first(), Some(&Seen::Other(Event::Size { cols: 80, rows: 24 })), "{:?}", pane.seen);
    until_driver(&mut pane, Some(true)).await;
    pane.attachment.input("hello from alice\r").unwrap();
    pane.until_shows("hello from alice").await;
}

#[tokio::test]
async fn a_late_joiner_gets_the_screen_as_it_is_and_watches() {
    let m = Machine::new();
    let alice = m.connect("alice").await;
    let started = start(&alice, &["/bin/cat"]).await;
    let mut driving = attach(&alice, &started.terminal).await;
    until_driver(&mut driving, Some(true)).await;
    driving.attachment.input("typed before bob came\r").unwrap();
    driving.until_shows("typed before bob came").await;

    let (_bobs, bob) = member(&m, &alice, &started.session, "bob").await;
    let mut watching = attach(&bob, &started.terminal).await;
    watching.until("the redraw", |e| matches!(e, Event::Redraw(_))).await;
    assert!(watching.screen.text().contains("typed before bob came"), "{}", watching.screen.text());
    until_driver(&mut watching, Some(false)).await;
    driving.attachment.input("and after\r").unwrap();
    watching.until_shows("and after").await;
}

#[tokio::test]
async fn resizing_while_driving_resizes_the_terminal_for_everyone() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    let started = start(&client, &["/bin/cat"]).await;
    let mut driving = attach(&client, &started.terminal).await;
    until_driver(&mut driving, Some(true)).await;
    // A terminal is attached once per client: the watcher is another,
    // another person (D26).
    let (_bobs, bob) = member(&m, &client, &started.session, "bob").await;
    let mut watching = attach(&bob, &started.terminal).await;
    until_driver(&mut watching, Some(false)).await;

    driving.attachment.resize(Size::new(100, 30)).unwrap();
    driving.until("the new size", |e| *e == Event::Size { cols: 100, rows: 30 }).await;
    watching.until("the new size, watching", |e| *e == Event::Size { cols: 100, rows: 30 }).await;
    let mut list = client.sessions().await.unwrap();
    until_listed(&mut list, "the list to show the new size", |s| {
        find(s, &started.terminal).is_some_and(|t| t.size == Size::new(100, 30))
    })
    .await;
}

#[tokio::test]
async fn a_watchers_keys_and_size_reach_nothing_until_it_takes_control() {
    let m = Machine::new();
    let alice = m.connect("alice").await;
    let started = start(&alice, &["/bin/cat"]).await;
    // Bob, another person, drives it (attached first); Alice, its owner,
    // watches, then takes it.
    let (_bobs, bob) = member(&m, &alice, &started.session, "bob").await;
    let mut driving = attach(&bob, &started.terminal).await;
    until_driver(&mut driving, Some(true)).await;
    let mut watching = attach(&alice, &started.terminal).await;
    until_driver(&mut watching, Some(false)).await;

    // In this order on one attachment: what it does while watching
    // happens before it drives.
    watching.attachment.resize(Size::new(40, 10)).unwrap();
    watching.attachment.input("typed while watching\r").unwrap();
    watching.attachment.take().unwrap();
    until_driver(&mut watching, Some(true)).await;
    watching.attachment.input("typed while driving\r").unwrap();
    watching.until_shows("typed while driving").await;
    assert!(!watching.screen.text().contains("typed while watching"), "{}", watching.screen.text());
    // The terminal took the watcher's size only once it drove.
    let drove = watching.seen.iter().position(|s| matches!(s, Seen::Other(Event::Driver(Some(d))) if d.is_you));
    let resized = watching.seen.iter().position(|s| *s == Seen::Other(Event::Size { cols: 40, rows: 10 }));
    assert!(drove.is_some() && resized > drove, "{:?}", watching.seen);
}

#[tokio::test]
async fn a_watcher_that_falls_behind_hears_the_new_size_before_its_redraw() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    // Bounded: once the driver says go, 8 MB once,
    // carriage returns only, so the screen stays as it is and has no
    // scrollback, then `cat`.
    let fill = "read go; head -c 8000000 /dev/zero | tr '\\000' '\\015'; echo FILLED; exec /bin/cat";
    let started = start(&client, &["/bin/sh", "-c", fill]).await;
    let mut driving = attach(&client, &started.terminal).await;
    until_driver(&mut driving, Some(true)).await;
    let (_bobs, bob) = member(&m, &client, &started.session, "bob").await;
    let mut watching = attach(&bob, &started.terminal).await;
    until_driver(&mut watching, Some(false)).await;
    // The watcher reads nothing from here, so it feeds nothing and grants
    // no credit back: the output takes all of its channel's credit, and
    // it falls behind. Meanwhile 3000 resizes (rows only, so nothing
    // reflows); the last is the one it must hear.
    driving.attachment.input("\r").unwrap();
    driving.until_shows("FILLED").await;
    for batch in 0..6u16 {
        for i in 0..500u16 {
            driving.attachment.resize(Size::new(80, 24 + i % 2)).unwrap();
        }
        let last = Size::new(80, 30 + batch);
        driving.attachment.resize(last).unwrap();
        let what = format!("the driver to see {last}");
        driving.until(&what, |e| *e == Event::Size { cols: last.cols, rows: last.rows }).await;
    }
    driving.attachment.resize(Size::new(100, 30)).unwrap();
    driving.until("the new size", |e| *e == Event::Size { cols: 100, rows: 30 }).await;
    driving.attachment.input("ALL DONE\r").unwrap();
    driving.until_shows("ALL DONE").await;

    let caught_up = watching.seen.len();
    watching.until_shows("ALL DONE").await;
    let after = &watching.seen[caught_up..];
    let redraw = after.iter().rposition(|s| *s == Seen::Redraw);
    let resized = after.iter().position(|s| *s == Seen::Other(Event::Size { cols: 100, rows: 30 }));
    assert!(redraw.is_some(), "the watcher never fell behind (no redraw): {}", support::summary(after));
    assert!(resized.is_some_and(|s| Some(s) < redraw), "the redraw came before its size: {}", support::summary(after));
    assert_eq!(watching.screen.size(), (100, 30));
    // While it read nothing, the changes of size kept only the latest: far
    // fewer than the 3000 made.
    let sizes = after.iter().filter(|s| matches!(s, Seen::Other(Event::Size { .. }))).count();
    assert!(sizes < 100, "{sizes} sizes: {}", support::summary(after));
}

#[tokio::test]
async fn taking_control_moves_the_driver_and_handing_back_goes_to_who_drove_before() {
    let m = Machine::new();
    let alice = m.connect("alice").await;
    let started = start(&alice, &["/bin/cat"]).await;
    // Bob, an editor (another person), drives it; Alice, its owner, takes.
    let (_bobs, bob) = member(&m, &alice, &started.session, "bob").await;
    let mut b = attach(&bob, &started.terminal).await;
    until_driver(&mut b, Some(true)).await;
    let mut a = attach(&alice, &started.terminal).await;
    until_driver(&mut a, Some(false)).await;

    a.attachment.take().unwrap();
    until_driver(&mut a, Some(true)).await;
    b.until("bob to see alice drive", |e| matches!(e, Event::Driver(Some(d)) if !d.is_you && d.name == "alice")).await;

    // Handing back: the daemon gives it to who drove before, bob, and tells
    // both how.
    a.attachment.hand_back().unwrap();
    until_driver(&mut b, Some(true)).await;
    let back = |e: &Event| matches!(e, Event::ControlMoved(m) if m.how == yori_client::ControlHow::HandedBack);
    a.until("alice told she handed back", back).await;
    b.until("bob told alice handed back", back).await;
    // With nobody who drove before watching, handing back leaves nobody
    // (whichever reaches the daemon first, alice's going or bob's hand-back).
    drop(a);
    b.attachment.hand_back().unwrap();
    until_driver(&mut b, None).await;
}

#[tokio::test]
async fn ending_a_terminal_ends_its_program_and_its_attachments() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    let started = start(&client, &["/bin/cat"]).await;
    let mut pane = attach(&client, &started.terminal).await;
    until_driver(&mut pane, Some(true)).await;
    within("ending", client.end(&started.terminal)).await.expect("ended");
    pane.until("the exit", |e| matches!(e, Event::Exited(_))).await;
    pane.until_ended().await;
    let mut list = client.sessions().await.unwrap();
    until_listed(&mut list, "it to be listed as not running", |s| !running(s, &started.terminal)).await;
}

#[tokio::test]
async fn a_program_that_exits_says_its_exit_code_and_can_be_removed() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    let started = start(&client, &["/bin/sh", "-c", "read line; exit 7"]).await;
    let mut pane = attach(&client, &started.terminal).await;
    until_driver(&mut pane, Some(true)).await;
    pane.attachment.input("\r").unwrap();
    pane.until("exit code 7", |e| *e == Event::Exited(Some(7))).await;
    pane.until_ended().await;
    // Once it said so, it is never listed as running again: listed as
    // exited with its code, or gone where the daemon drops exited ones.
    let mut list = client.sessions().await.unwrap();
    let exited = |s: &[yori_client::Session]| match find(s, &started.terminal) {
        Some(t) => t.state == TerminalState::Exited { code: Some(7) },
        None => true,
    };
    assert!(exited(&list.now()), "{:?}", list.now());
    within("removing", client.remove(&started.terminal)).await.expect("an exited terminal can be removed");
    until_listed(&mut list, "it to be gone", |s| find(s, &started.terminal).is_none()).await;
}

#[tokio::test]
async fn detaching_leaves_the_terminal_running_with_its_screen() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    let started = start(&client, &["/bin/cat"]).await;
    let mut pane = attach(&client, &started.terminal).await;
    until_driver(&mut pane, Some(true)).await;
    pane.attachment.input("still here\r").unwrap();
    pane.until_shows("still here").await;
    pane.attachment.detach();

    let mut list = client.sessions().await.unwrap();
    assert!(running(&list.now(), &started.terminal), "{:?}", list.now());
    let mut again = attach(&client, &started.terminal).await;
    again.until("the redraw", |e| matches!(e, Event::Redraw(_))).await;
    assert!(again.screen.text().contains("still here"), "{}", again.screen.text());
    // Nobody drove once it detached, so attaching again drives.
    until_driver(&mut again, Some(true)).await;
    until_listed(&mut list, "it to be listed driven by this client", |s| {
        find(s, &started.terminal).is_some_and(|t| t.driver.as_ref().is_some_and(|d| d.is_you))
    })
    .await;
}

#[tokio::test]
async fn refused_requests_say_why_and_change_nothing() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    let started = start(&client, &["/bin/cat"]).await;
    let mut list = client.sessions().await.unwrap();
    let before = list.now();

    let mut no_rows = StartTerminal {
        session: None,
        folder: None,
        command: None,
        size: Size::new(80, 0),
        keep: Some(false),
        conversation: None,
    };
    assert!(matches!(client.start(no_rows.clone()).await, Err(Error::Refused(_))), "a size with no rows");
    no_rows.size = SIZE;
    no_rows.command = Some(Vec::new());
    assert!(matches!(client.start(no_rows.clone()).await, Err(Error::Refused(_))), "an empty command");
    no_rows.command = Some(vec![m.home.join("no such program").display().to_string()]);
    assert!(matches!(client.start(no_rows).await, Err(Error::Refused(_))), "a program that isn't there");

    let nobody = TerminalId::new("no-such-terminal");
    assert!(matches!(client.attach(&nobody, SIZE).await, Err(Error::Refused(_))), "attaching to nothing");
    assert!(matches!(client.end(&nobody).await, Err(Error::Refused(_))), "ending nothing");
    let refused = client.remove(&started.terminal).await;
    assert!(matches!(refused, Err(Error::Refused(_))), "removing a running terminal: {refused:?}");

    let mut pane = attach(&client, &started.terminal).await;
    until_driver(&mut pane, Some(true)).await;
    pane.attachment.resize(Size::new(0, 0)).unwrap();
    pane.until("the refusal", |e| matches!(e, Event::Error(_))).await;
    // Nothing changed: the same terminals, running, at the same size.
    let now = until_listed(&mut list, "the list as it was", |s| running(s, &started.terminal)).await;
    let ids = |s: &[yori_client::Session]| -> Vec<TerminalId> {
        s.iter().flat_map(|s| &s.terminals).map(|t| t.id.clone()).collect()
    };
    assert_eq!(ids(&now), ids(&before));
    assert_eq!(find(&now, &started.terminal).unwrap().size, SIZE);
    assert!(!pane.seen.iter().any(|s| matches!(s, Seen::Other(Event::Size { cols: 0, .. }))), "{:?}", pane.seen);
}

#[tokio::test]
async fn ending_a_terminal_holds_up_no_other_request() {
    let m = Machine::new();
    let client = std::sync::Arc::new(m.connect("alice").await);
    // It ignores hangup and terminate, so ending it takes until the kill
    // (about 2 s); 30 s at most either way.
    let stubborn = start(&client, &["/bin/sh", "-c", "trap '' HUP TERM; sleep 30"]).await;
    let ending = {
        let client = client.clone();
        tokio::spawn(async move { client.end(&stubborn.terminal).await })
    };
    let mut list = client.sessions().await.unwrap();
    let mut ending = std::pin::pin!(ending);
    tokio::select! {
        biased;
        another = within("starting while one is ending", start(&client, &["/bin/cat"])) => {
            until_listed(&mut list, "the new one", |s| running(s, &another.terminal)).await;
        }
        ended = &mut ending => panic!("ending returned first: {ended:?}"),
    }
    within("the stubborn one to end", &mut ending).await.unwrap().expect("ended");
}

#[tokio::test]
async fn several_terminals_share_a_session_where_the_daemon_has_sessions() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    if !client.can(Feature::Sessions) {
        eprintln!("skipped: this daemon has no sessions of several terminals");
        return;
    }
    let first = start(&client, &["/bin/cat"]).await;
    let what = StartTerminal {
        session: Some(first.session.clone()),
        folder: None,
        command: Some(vec!["/bin/cat".into()]),
        size: SIZE,
        keep: Some(false),
        conversation: None,
    };
    let second = within("starting in the same session", client.start(what)).await.expect("started");
    assert_eq!(second.session, first.session);
    let mut list = client.sessions().await.unwrap();
    let sessions = until_listed(&mut list, "both in one session", |s| {
        s.iter().any(|s| s.id == first.session && s.terminals.len() == 2)
    })
    .await;
    let session = sessions.iter().find(|s| s.id == first.session).unwrap();
    let ids: Vec<&TerminalId> = session.terminals.iter().map(|t| &t.id).collect();
    assert_eq!(ids, [&first.terminal, &second.terminal], "in the order they were started");
}

#[test]
fn the_client_works_from_a_plain_thread_with_no_runtime() {
    // As the app's own executor drives it: no tokio here at all.
    let m = Machine::new();
    let options = m.options("alice");
    let (said, heard) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        support::block_on(async {
            let client = Client::connect_with(options).await.expect("connected");
            let started = client
                .start(StartTerminal {
                    session: None,
                    folder: None,
                    command: Some(vec!["/bin/cat".into()]),
                    size: SIZE,
                    keep: Some(false),
                    conversation: None,
                })
                .await
                .expect("started");
            let attachment = client.attach(&started.terminal, SIZE).await.expect("attached");
            let mut pane = Pane::new(attachment, SIZE);
            pane.attachment.input("from a plain thread\r").unwrap();
            while !pane.screen.text().contains("from a plain thread") {
                let event = pane.attachment.next().await;
                assert!(pane.take_in(event), "the attachment ended: {}", pane.state());
            }
            let _ = said.send(());
        })
    });
    let done = heard.recv_timeout(support::WAIT);
    assert!(done.is_ok(), "the plain thread didn't see its output within {} s", support::WAIT.as_secs());
    thread.join().unwrap();
}

#[tokio::test]
async fn a_daemon_restart_is_reconnected_by_itself_with_a_redraw() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    let started = start(&client, &["/bin/cat"]).await;
    let mut pane = attach(&client, &started.terminal).await;
    until_driver(&mut pane, Some(true)).await;
    pane.attachment.input("before the restart\r").unwrap();
    pane.until_shows("before the restart").await;
    let old = m.daemon().unwrap();

    let said = m.restart();
    assert!(said.contains("restarted onto"), "{said}");
    pane.until("reconnecting", |e| *e == Event::Reconnecting).await;
    pane.until("the redraw after reconnecting", |e| matches!(e, Event::Redraw(_))).await;
    assert!(pane.screen.text().contains("before the restart"), "{}", pane.screen.text());
    assert_ne!(m.daemon(), Some(old), "a new daemon runs");

    until_driver(&mut pane, Some(true)).await;
    pane.attachment.input("after the restart\r").unwrap();
    pane.until_shows("after the restart").await;
    // Requests carry on too, on the new daemon.
    let another = start(&client, &["/bin/cat"]).await;
    let mut list = client.sessions().await.unwrap();
    until_listed(&mut list, "both terminals", |s| running(s, &started.terminal) && running(s, &another.terminal)).await;
    // The client started the first daemon and never another while it
    // handed over.
    assert_eq!(m.starts(), 1, "the client ran yori to start a daemon again");
}

#[tokio::test]
async fn a_daemon_stopped_for_good_is_started_again_and_reconnected() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    let started = start(&client, &["/bin/cat"]).await;
    let mut pane = attach(&client, &started.terminal).await;
    until_driver(&mut pane, Some(true)).await;
    pane.attachment.input("before it stopped\r").unwrap();
    pane.until_shows("before it stopped").await;

    let old = m.kill_daemon();
    // Meanwhile a request is answered at once, never held.
    let what =
        StartTerminal { session: None, folder: None, command: None, size: SIZE, keep: Some(false), conversation: None };
    let away = within("an answer while the daemon is away", client.start(what)).await;
    assert!(matches!(away, Err(Error::Disconnected | Error::NoDaemon(_))), "{away:?}");
    pane.until("reconnecting", |e| *e == Event::Reconnecting).await;
    pane.until("the redraw after reconnecting", |e| matches!(e, Event::Redraw(_))).await;
    // Its program kept running in its holder; the new daemon rebuilt the
    // screen from what the holder kept.
    assert!(pane.screen.text().contains("before it stopped"), "{}", pane.screen.text());
    let new = m.daemon().expect("the client started a daemon again");
    assert_ne!(new, old);
    assert_eq!(m.starts(), 2, "started at first, and again once");
    until_driver(&mut pane, Some(true)).await;
    pane.attachment.input("after it started again\r").unwrap();
    pane.until_shows("after it started again").await;
}

#[tokio::test]
async fn an_exited_terminal_stays_listed_with_its_last_screen_until_it_is_removed() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    let started = start(&client, &["/bin/sh", "-c", "echo last words; read line; exit 4"]).await;
    let list = client.sessions().await.unwrap();
    let mut pane = attach(&client, &started.terminal).await;
    until_driver(&mut pane, Some(true)).await;
    pane.until_shows("last words").await;
    pane.attachment.input("\r").unwrap();
    pane.until("exit code 4", |e| *e == Event::Exited(Some(4))).await;
    // The list said so first: it is never behind the pane.
    let exited = |s: &[yori_client::Session]| {
        find(s, &started.terminal).is_some_and(|t| t.state == TerminalState::Exited { code: Some(4) })
    };
    assert!(exited(&list.now()), "{:?}", list.now());
    pane.until_ended().await;
    // Attached again (by this client, once its channel has closed): its
    // last screen, nobody driving, and how it ended.
    let mut again = attach(&client, &started.terminal).await;
    again.until("the exit, again", |e| *e == Event::Exited(Some(4))).await;
    assert!(again.screen.text().contains("last words"), "{}", again.screen.text());
    assert!(!again.seen.iter().any(|s| matches!(s, Seen::Other(Event::Driver(Some(_))))), "{:?}", again.seen);
    again.until_ended().await;
    assert!(find(&list.now(), &started.terminal).is_some_and(|t| t.driver.is_none()));
    // Still listed, exited, until it is removed.
    assert!(exited(&list.now()), "{:?}", list.now());
    within("removing", client.remove(&started.terminal)).await.expect("removed");
    assert!(find(&list.now(), &started.terminal).is_none(), "removing returns once it is gone");
}

#[tokio::test]
async fn a_terminal_can_be_kept_from_the_start_and_unkept_later() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    if !client.can(Feature::Keep) {
        eprintln!("skipped: this daemon doesn't keep terminals");
        return;
    }
    let what = StartTerminal {
        session: None,
        folder: None,
        command: Some(vec!["/bin/cat".into()]),
        size: SIZE,
        keep: Some(true),
        conversation: None,
    };
    let started = within("starting a kept terminal", client.start(what)).await.expect("started");
    let mut list = client.sessions().await.unwrap();
    until_listed(&mut list, "it to be listed kept", |s| find(s, &started.terminal).is_some_and(|t| t.keep)).await;
    within("unkeeping", client.keep(&started.terminal, false)).await.expect("unkept");
    assert!(find(&list.now(), &started.terminal).is_some_and(|t| !t.keep), "{:?}", list.now());
    within("keeping", client.keep(&started.terminal, true)).await.expect("kept");
    assert!(find(&list.now(), &started.terminal).is_some_and(|t| t.keep), "{:?}", list.now());
}

#[tokio::test]
async fn keep_left_unsaid_is_the_daemons_setting_and_local_members_have_no_fingerprint() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    let what = StartTerminal {
        session: None,
        folder: None,
        command: Some(vec!["/bin/cat".into()]),
        size: SIZE,
        keep: None,
        conversation: None,
    };
    let started = within("starting a terminal", client.start(what)).await.expect("started");
    let mut list = client.sessions().await.unwrap();
    until_listed(&mut list, "it to be listed", |s| find(s, &started.terminal).is_some()).await;
    // A scratch home has no config.toml: keep_by_default is false.
    assert!(find(&list.now(), &started.terminal).is_some_and(|t| !t.keep), "{:?}", list.now());
    let mut a = attach(&client, &started.terminal).await;
    a.until("alice watching", |e| matches!(e, Event::Watchers(w) if w.iter().any(|m| m.is_you))).await;
    let watchers = a.seen.iter().rev().find_map(|s| match s {
        Seen::Other(Event::Watchers(w)) => Some(w.clone()),
        _ => None,
    });
    assert!(watchers.unwrap().iter().all(|m| m.fingerprint.is_none()), "this machine's own socket proves no key");
}

#[tokio::test]
async fn the_driver_hands_a_terminal_over_to_someone_watching_it() {
    let m = Machine::new();
    let alice = m.connect("alice").await;
    let started = start(&alice, &["/bin/cat"]).await;
    let mut a = attach(&alice, &started.terminal).await;
    until_driver(&mut a, Some(true)).await;
    let (_bobs, bob) = member(&m, &alice, &started.session, "bob").await;
    let mut b = attach(&bob, &started.terminal).await;
    until_driver(&mut b, Some(false)).await;
    // Alice hears who watches, bob among them, and hands it to him.
    a.until("bob watching", |e| matches!(e, Event::Watchers(w) if w.iter().any(|m| m.name == "bob"))).await;
    let watchers = a.seen.iter().rev().find_map(|s| match s {
        Seen::Other(Event::Watchers(w)) => Some(w.clone()),
        _ => None,
    });
    let to = watchers.unwrap().into_iter().find(|m| !m.is_you).expect("bob watches");
    a.attachment.give(to.id).unwrap();
    until_driver(&mut b, Some(true)).await;
    a.until("alice to see bob drive", |e| matches!(e, Event::Driver(Some(d)) if d.name == "bob")).await;
    b.attachment.input("typed by bob\r").unwrap();
    b.until_shows("typed by bob").await;
}

#[tokio::test]
async fn control_and_presence_are_per_terminal() {
    let m = Machine::new();
    let alice = m.connect("alice").await;
    if !alice.can(Feature::Sessions) {
        eprintln!("skipped: this daemon has no sessions of several terminals");
        return;
    }
    let first = start(&alice, &["/bin/cat"]).await;
    let what = StartTerminal {
        session: Some(first.session.clone()),
        folder: None,
        command: Some(vec!["/bin/cat".into()]),
        size: SIZE,
        keep: Some(false),
        conversation: None,
    };
    let second = within("a second terminal", alice.start(what)).await.expect("started");
    let (_bobs, bob) = member(&m, &alice, &first.session, "bob").await;
    // Alice drives the first, bob the second: one driver per terminal.
    let mut a1 = attach(&alice, &first.terminal).await;
    until_driver(&mut a1, Some(true)).await;
    let mut b2 = attach(&bob, &second.terminal).await;
    until_driver(&mut b2, Some(true)).await;
    // Bob watches the first too; alice's pane there hears it, and still drives.
    let mut b1 = attach(&bob, &first.terminal).await;
    until_driver(&mut b1, Some(false)).await;
    a1.until("bob watching the first", |e| matches!(e, Event::Watchers(w) if w.len() == 2)).await;
    a1.attachment.input("alice's\r").unwrap();
    b2.attachment.input("bob's\r").unwrap();
    a1.until_shows("alice's").await;
    b2.until_shows("bob's").await;
    assert!(!a1.screen.text().contains("bob's"), "{}", a1.screen.text());
    // The list says the same, per terminal, for every client.
    let mut list = alice.sessions().await.unwrap();
    let names = |t: Option<&yori_client::Terminal>| -> (Option<String>, Vec<String>) {
        let t = t.expect("listed");
        (t.driver.as_ref().map(|d| d.name.clone()), t.watchers.iter().map(|w| w.name.clone()).collect())
    };
    let sessions = until_listed(&mut list, "both drivers listed", |s| {
        names(find(s, &first.terminal)).0.as_deref() == Some("alice")
            && names(find(s, &second.terminal)).0.as_deref() == Some("bob")
            && names(find(s, &first.terminal)).1.len() == 2
    })
    .await;
    assert_eq!(names(find(&sessions, &second.terminal)).1, ["bob"]);
    let driver = find(&sessions, &first.terminal).unwrap().driver.clone().unwrap();
    assert!(driver.is_you, "alice's own client lists her as you");
}

#[tokio::test]
async fn leaving_a_session_ends_its_attachments_and_leaves_its_terminals_running() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    let started = start(&client, &["/bin/cat"]).await;
    let mut pane = attach(&client, &started.terminal).await;
    until_driver(&mut pane, Some(true)).await;
    within("leaving", client.leave(&started.session)).await.expect("left");
    pane.until_ended().await;
    assert!(!pane.seen.iter().any(|s| matches!(s, Seen::Other(Event::Exited(_) | Event::Lost))), "{:?}", pane.seen);
    let mut list = client.sessions().await.unwrap();
    until_listed(&mut list, "it running, watched by nobody", |s| {
        find(s, &started.terminal).is_some_and(|t| t.state == TerminalState::Running && t.watchers.is_empty())
    })
    .await;
}

/// What a list says, without who is "you" (each client is its own).
fn shown(sessions: &[yori_client::Session]) -> Vec<String> {
    let mut lines = Vec::new();
    for s in sessions {
        lines.push(format!("{} {}", s.id, s.name));
        for t in &s.terminals {
            let driver = t.driver.as_ref().map(|d| d.name.clone());
            let watchers: Vec<&str> = t.watchers.iter().map(|w| w.name.as_str()).collect();
            lines.push(format!("  {} {} {:?} {} {:?} {watchers:?} {}", t.id, t.name, t.state, t.size, driver, t.keep));
        }
    }
    lines.sort();
    lines
}

#[tokio::test]
async fn a_client_away_while_things_change_comes_back_to_the_list_a_fresh_snapshot_has() {
    let m = Machine::new();
    let alice = m.connect("alice").await;
    let bob = m.connect("bob").await;
    let staying = start(&bob, &["/bin/cat"]).await;
    let ending = start(&bob, &["/bin/cat"]).await;
    let removed = start(&bob, &["/bin/sh", "-c", "exit 5"]).await;
    let mut list = alice.sessions().await.unwrap();
    until_listed(&mut list, "the three terminals", |s| {
        find(s, &staying.terminal).is_some()
            && find(s, &ending.terminal).is_some()
            && find(s, &removed.terminal).is_some_and(|t| t.state == TerminalState::Exited { code: Some(5) })
    })
    .await;

    // Alice's client is away (the same daemon runs) while bob changes
    // things: a terminal started, one ended, one removed, one kept.
    alice.hold_disconnected(true);
    let started = start(&bob, &["/bin/cat"]).await;
    within("ending", bob.end(&ending.terminal)).await.expect("ended");
    within("removing", bob.remove(&removed.terminal)).await.expect("removed");
    within("keeping", bob.keep(&staying.terminal, true)).await.expect("kept");
    let fresh = m.connect("carol").await;
    let want = shown(&fresh.sessions().await.unwrap().now());
    assert!(find(&fresh.sessions().await.unwrap().now(), &started.terminal).is_some());

    // Back: it resumes after the last event it applied, and its list is
    // the fresh snapshot's.
    alice.hold_disconnected(false);
    let got = until_listed(&mut list, "alice's list to be the fresh snapshot's", |s| shown(s) == want).await;
    assert!(find(&got, &removed.terminal).is_none());
    assert!(find(&got, &ending.terminal).is_some_and(|t| t.state != TerminalState::Running));
    // And it carries on from there: a change after it comes as an event.
    within("ending another", bob.end(&started.terminal)).await.expect("ended");
    until_listed(&mut list, "the next change", |s| !running(s, &started.terminal)).await;
}

/// `laptop` dialing `studio` (each a machine with a daemon running), which
/// trusts the laptop's key as a device: alice at the laptop, bob at studio.
async fn laptop_trusted_by(laptop: &Machine, studio: &Machine) -> (Client, Client) {
    let here = laptop.connect("alice").await;
    let bob = studio.connect("bob").await;
    studio.yori(&["trust", "add", "--device", &key_of(laptop), "--name", "laptop"]);
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("studio listens").to_string();
    laptop.yori(&["machines", "add", "studio", &at, "--key", &key_of(studio)]);
    (here, bob)
}

fn key_of(m: &Machine) -> String {
    let json: serde_json::Value = serde_json::from_str(&m.yori(&["key", "--json"])).unwrap();
    json["key"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn keys_typed_while_another_machine_is_away_are_never_sent_when_it_is_back() {
    // A real outage: studio's daemon crashes, and bob's next client (not one from before) starts it on its kept port.
    let (laptop, studio) = (Machine::new(), Machine::quick());
    let (_here, bob) = laptop_trusted_by(&laptop, &studio).await;
    studio.keep_port();
    drop(bob);
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    let started = start(&remote, &["/bin/cat"]).await;
    let mut pane = attach(&remote, &started.terminal).await;
    until_driver(&mut pane, Some(true)).await;
    pane.attachment.input("before\r").unwrap();
    pane.until_shows("before").await;
    studio.kill_daemon();
    pane.until("reconnecting", |e| matches!(e, Event::Reconnecting)).await;
    // Typed while it is away: never sent on the next connection.
    let _ = pane.attachment.input("typed-blind\r");
    let _bob = studio.connect("bob").await;
    pane.until("the redraw after", |e| matches!(e, Event::Redraw(_))).await;
    until_driver(&mut pane, Some(true)).await;
    pane.attachment.input("typed-after\r").unwrap();
    pane.until_shows("typed-after").await;
    assert!(!pane.screen.text().contains("typed-blind"), "{}", pane.screen.text());
}

#[tokio::test]
async fn a_machine_with_no_room_turns_a_connection_away_for_now_and_it_is_tried_again() {
    // (A client dropped doesn't close its connection: studio frees its place
    // once it has heard nothing for 3 s.)
    let (laptop, studio) = (Machine::new(), Machine::quick());
    let (_here, _bob) = laptop_trusted_by(&laptop, &studio).await;
    let connect = || Client::connect_to_with(laptop.options("alice"), "studio");
    let remote = within("reaching studio", connect()).await.unwrap();
    let started = start(&remote, &["/bin/cat"]).await;
    let mut pane = attach(&remote, &started.terminal).await;
    until_driver(&mut pane, Some(true)).await;
    // Seven more with the same key: the most one key may have.
    let mut others = Vec::new();
    for _ in 0..7 {
        others.push(within("another connection", connect()).await.unwrap());
    }
    // A ninth is turned away for now, saying why: not untrusted.
    let ninth = within("a ninth", connect()).await;
    assert!(matches!(&ninth, Err(Error::NoDaemon(why)) if why.contains("8 connections")), "{:?}", ninth.err());
    // The first loses its connection while studio is full: it is turned
    // away, and keeps trying until there is room.
    remote.hold_disconnected(true);
    pane.until("reconnecting", |e| matches!(e, Event::Reconnecting)).await;
    let filler = eventually(support::WAIT, async || connect().await)
        .await
        .unwrap_or_else(|e| panic!("never took its place: {e:?}"));
    let mut state = remote.state();
    remote.hold_disconnected(false);
    within("turned away for now", async {
        loop {
            if matches!(state.now(), MachineState::Offline { ref why, .. } if why.contains("8 connections")) {
                break;
            }
            state.next().await;
        }
    })
    .await;
    let meanwhile = remote.end(&started.terminal).await;
    assert!(!matches!(meanwhile, Err(Error::NotTrusted(_))), "{meanwhile:?}");
    drop(filler);
    pane.until("the redraw once there is room", |e| matches!(e, Event::Redraw(_))).await;
    pane.attachment.input("back\r").unwrap();
    pane.until_shows("back").await;
}

#[tokio::test]
async fn another_machine_is_reached_by_key_with_the_same_interface_until_it_stops_trusting_this_one() {
    let (laptop, studio) = (Machine::new(), Machine::new());
    let here = laptop.connect("alice").await;
    let bob = studio.connect("bob").await;
    let key = |m: &Machine| -> String {
        let json: serde_json::Value = serde_json::from_str(&m.yori(&["key", "--json"])).unwrap();
        json["key"].as_str().unwrap().to_string()
    };
    studio.yori(&["trust", "add", "--device", &key(&laptop), "--name", "laptop"]);
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("studio listens").to_string();
    laptop.yori(&["machines", "add", "studio", &at, "--key", &key(&studio)]);

    // The machines this home dials, and this machine as others know it.
    let machines = within("listing machines", here.machines()).await.unwrap();
    let [studio_seen] = machines.as_slice() else { panic!("{machines:?}") };
    assert_eq!((studio_seen.name.as_str(), &studio_seen.gives), ("studio", &yori_client::Gives::Owner));
    assert_eq!(studio_seen.addresses, std::slice::from_ref(&at));
    let me = within("this machine's key", here.key()).await.unwrap();
    let theirs = within("studio's key", bob.key()).await.unwrap();
    assert_eq!(studio_seen.fingerprint, theirs.fingerprint);
    assert_ne!(me.fingerprint, theirs.fingerprint);

    // An unknown machine is refused, listing those there are.
    let unknown = within("an unknown machine", Client::connect_to_with(laptop.options("alice"), "nope")).await;
    assert!(matches!(&unknown, Err(Error::NotAnswered(why)) if why.contains("studio")), "{:?}", unknown.err());

    // Studio, from the laptop: the same calls as on this machine.
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    let started = start(&remote, &["/bin/cat"]).await;
    let mut pane = attach(&remote, &started.terminal).await;
    until_driver(&mut pane, Some(true)).await;
    pane.attachment.input("typed from the laptop\r").unwrap();
    pane.until_shows("typed from the laptop").await;
    let mut list = bob.sessions().await.unwrap();
    until_listed(&mut list, "bob, at studio, to see it", |s| running(s, &started.terminal)).await;

    // Its connection ends (as a long outage ends it): keys typed until it
    // is back are never sent on the next connection; once back the pane is
    // redrawn and typing works.
    remote.hold_disconnected(true);
    pane.until("reconnecting", |e| matches!(e, Event::Reconnecting)).await;
    let _ = pane.attachment.input("typed-blind\r");
    remote.hold_disconnected(false);
    pane.until("the redraw after", |e| matches!(e, Event::Redraw(_))).await;
    until_driver(&mut pane, Some(true)).await;
    pane.attachment.input("typed-after\r").unwrap();
    pane.until_shows("typed-after").await;
    assert!(!pane.screen.text().contains("typed-blind"), "{}", pane.screen.text());

    // Studio stops trusting the laptop: the connection ends, and the
    // client says why and tries no more.
    // (Another device stays trusted, so studio still listens and refuses.)
    let desk = Machine::new();
    studio.yori(&["trust", "add", "--device", &key(&desk), "--name", "desk"]);
    studio.yori(&["trust", "rm", "laptop", "--yes"]);
    pane.until("reconnecting", |e| matches!(e, Event::Reconnecting)).await;
    let refused = eventually(support::WAIT, async || match remote.end(&started.terminal).await {
        Err(Error::NotTrusted(why)) => Ok(why),
        other => Err(other),
    })
    .await
    .unwrap_or_else(|last| panic!("never told why: {last:?}"));
    assert!(refused.contains("your key"), "{refused}");
    // Its state says so too, and stays.
    assert!(
        matches!(remote.state().now(), MachineState::NotTrusted { ref why } if why.contains("your key")),
        "{:?}",
        remote.state().now()
    );

    // This home's daemon keeps the refusal: a client made now says it at
    // once, never dialing. The reaches this client told before it (as it
    // reached studio, and again after its connection came back) are told
    // in order, so none lands after the refusal and forgets it, and a
    // connection closed with a refusal is told as one, never as reached to its
    // end.
    let kept = within("studio again", Client::connect_to_with(laptop.options("alice"), "studio")).await;
    assert!(matches!(&kept, Err(Error::NotTrusted(why)) if why.contains("your key")), "{:?}", kept.err());

    // Forgetting it: this home dials it no more (`yori machines rm`).
    within("forgetting studio", here.forget("studio")).await.unwrap();
    let left = within("the machines after", here.machines()).await.unwrap();
    assert!(left.is_empty(), "{left:?}");
    let again = within("forgetting it again", here.forget("studio")).await;
    assert!(matches!(again, Err(Error::Refused(_))), "{again:?}");
}

#[tokio::test]
async fn a_machine_reached_is_kept_as_last_seen_by_this_homes_daemon_through_a_crash_and_said_by_its_client() {
    // The client that reaches another
    // machine tells this home's daemon, which keeps when, by its clock;
    // every client of the home lists it from then on, after the daemon
    // crashed too, and the client of that machine says it once it is off.
    let (laptop, studio) = (Machine::new(), Machine::quick());
    let here = laptop.connect("alice").await;
    assert!(here.can(Feature::MachineSeen));
    let key = |m: &Machine| -> String {
        let json: serde_json::Value = serde_json::from_str(&m.yori(&["key", "--json"])).unwrap();
        json["key"].as_str().unwrap().to_string()
    };
    let _bob = studio.connect("bob").await;
    studio.yori(&["trust", "add", "--device", &key(&laptop), "--name", "laptop"]);
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("studio listens").to_string();
    laptop.yori(&["machines", "add", "studio", &at, "--key", &key(&studio)]);
    let listed = within("listing machines", here.machines()).await.unwrap();
    assert_eq!(listed[0].last_seen, None, "never reached");

    let before = std::time::SystemTime::now() - std::time::Duration::from_secs(1);
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    // Told in the background as it was reached: kept by this home's daemon.
    let seen = eventually(support::WAIT, async || {
        let listed = here.machines().await.unwrap();
        listed[0].last_seen.ok_or(listed)
    })
    .await
    .unwrap_or_else(|listed| panic!("the laptop's daemon never kept it: {listed:?}"));
    assert!(seen >= before - std::time::Duration::from_secs(1), "{seen:?} before {before:?}");

    // The laptop's daemon crashes: the next one lists it all the same.
    drop(here);
    laptop.kill_daemon();
    let again = laptop.connect("alice").await;
    let kept = within("the machines after a crash", again.machines()).await.unwrap()[0].last_seen.expect("kept");
    // The same, or told again by the client still reaching studio once the
    // new daemon is up: either way within the wait for it.
    assert!(kept.duration_since(seen).unwrap_or_default() < support::WAIT, "{kept:?} {seen:?}");
    assert_eq!(yori_client::seen_words(kept.elapsed().unwrap_or_default()), "seen just now");

    // Studio stops (its daemon dies): its client says when it last was,
    // as it is dialed in vain.
    studio.kill_daemon();
    let offline = within("studio to be offline", async {
        let mut states = remote.state();
        loop {
            if let MachineState::Offline { last_seen, .. } = states.now() {
                break last_seen;
            }
            states.next().await;
        }
    })
    .await;
    assert!(offline.is_some_and(|at| at >= seen), "{offline:?}");
}

#[tokio::test]
async fn a_command_lines_own_connection_tells_its_home_each_period_it_answers_and_then_how_it_ended() {
    // A connection the command line holds itself (`yori invite --on`, say)
    // tells its home's daemon by the client crate's rule, as the app's
    // clients do: once each period (a minute) while the machine answers,
    // then its refusal as it closes saying it no longer trusts this home.
    // The home here is a stand-in that notes what it is told; the period
    // 300 ms.
    use std::sync::{Arc, Mutex};
    use yori_proto::{ClientMsg, Greeting, Hello, ServerMsg, Welcome};
    let (laptop, studio) = (Machine::new(), Machine::quick());
    let _here = laptop.connect("alice").await;
    let _bob = studio.connect("bob").await;
    let key = |m: &Machine| -> String {
        let json: serde_json::Value = serde_json::from_str(&m.yori(&["key", "--json"])).unwrap();
        json["key"].as_str().unwrap().to_string()
    };
    studio.yori(&["trust", "add", "--device", &key(&laptop), "--name", "laptop"]);
    studio.yori(&["trust", "add", "--device", &key(&Machine::new()), "--name", "desk"]);
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("studio listens").to_string();

    // The command line's dial, and hello there.
    let theirs = yori_net::PublicKey::parse(&key(&studio)).unwrap();
    let dialer = yori_net::quic::Dialer::new(yori_net::key::load(&laptop.home).unwrap(), Default::default());
    let quic = within(
        "dialing studio",
        dialer.dial("studio", &[at], yori_net::tls::Expect::Key(theirs), yori_net::quic::ALPN),
    )
    .await
    .unwrap();
    let (send, recv) = quic.open_stream().await.unwrap();
    let (mut rd, mut wr) = (yori_proto::reader(recv), yori_proto::writer(send));
    yori_proto::send_hello(&mut wr, &Hello { version: yori_proto::PROTOCOL_VERSION, name: "alice".into() })
        .await
        .unwrap();
    assert!(matches!(yori_proto::recv_greeting(&mut rd).await.unwrap(), Some(Greeting::Welcome(_))));

    // The stand-in home: what each connection to it says.
    let mut template = *b"/tmp/yori-XXXXXX\0";
    // SAFETY: a writable NUL-terminated template that outlives the call.
    let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
    assert!(!made.is_null());
    let home = std::path::PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
    let listener = tokio::net::UnixListener::bind(home.join("daemon.sock")).unwrap();
    // Each as it was told: a reach by its kind, a refusal by its words.
    let told: Arc<Mutex<Vec<Result<yori_proto::ReachKind, String>>>> = Arc::default();
    let noted = told.clone();
    let serving = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let (r, w) = stream.into_split();
            let (mut rd, mut wr) = (yori_proto::reader(r), yori_proto::writer(w));
            let _hello = yori_proto::recv_hello(&mut rd).await.unwrap().unwrap();
            let capabilities = yori_proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
            let welcome = Welcome { client_id: 1, role: yori_proto::Role::Owner, capabilities };
            yori_proto::send_greeting(&mut wr, &Greeting::Welcome(welcome)).await.unwrap();
            let (id, what) = match yori_proto::recv_on(&mut rd).await.unwrap() {
                Some((_, ClientMsg::MachineReached { id, refused: Some(why), .. })) => (id, Err(why)),
                Some((_, ClientMsg::ReachedMachine { id, kind, .. })) => (id, Ok(kind)),
                other => panic!("not told of a machine as this daemon's version would be: {other:?}"),
            };
            noted.lock().unwrap().push(what);
            yori_proto::send_on(&mut wr, 0, &ServerMsg::Done { id }).await.unwrap();
        }
    });
    let telling = tokio::spawn(yori_client::reach::keep_home_told(
        home.clone(),
        "alice".into(),
        *theirs.as_bytes(),
        quic.path(),
        std::time::Duration::from_millis(300),
    ));
    eventually(support::WAIT, async || holds(told.lock().unwrap().len() >= 3))
        .await
        .unwrap_or_else(|()| panic!("three periods never told: {:?}", told.lock().unwrap()));
    let answering = Ok(yori_proto::ReachKind::Answering);
    assert!(told.lock().unwrap().iter().all(|t| *t == answering), "each still answering: {:?}", told.lock().unwrap());

    // Studio stops trusting the laptop: the connection closes saying so,
    // which is told as that, last, and the telling ends.
    studio.yori(&["trust", "rm", "laptop", "--yes"]);
    within("the telling to end", telling).await.unwrap();
    let last = told.lock().unwrap().last().cloned();
    assert!(last.is_some_and(|t| t.is_err_and(|why| why.contains("your key"))), "{:?}", told.lock().unwrap());
    serving.abort();
    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn someone_at_another_machine_joins_with_a_key_code_once_both_confirm_and_is_removed_as_previewed() {
    use yori_client::{InviteEvent, Role};
    let (laptop, studio) = (Machine::new(), Machine::new());
    let kai = laptop.connect("kai").await;
    let bob = studio.connect("bob").await;
    let started = start(&bob, &["/bin/cat"]).await;

    // Bob invites, as an editor: the code is his to pass on.
    let ten = std::time::Duration::from_secs(600);
    let asking = std::time::Instant::now();
    let mut invitation =
        within("inviting", bob.invite(&started.session, Role::Editor, ten, yori_client::JoinFrom::Networks))
            .await
            .unwrap();
    assert_eq!((invitation.invite().role, invitation.invite().uses), (Role::Editor, 1));
    let code = invitation.code().to_string();
    let listed = within("listing invites", bob.invites()).await.unwrap();
    let between = asking.elapsed();
    // Its end as studio counts the time left: read twice,
    // the same to within the time between the two reads (and a second of
    // rounding, the time left being whole seconds).
    let [one] = listed.as_slice() else { panic!("{listed:?}") };
    let made = invitation.invite();
    let apart = |a: std::time::SystemTime, b: std::time::SystemTime| {
        a.duration_since(b).or_else(|_| b.duration_since(a)).unwrap()
    };
    let bound = between + std::time::Duration::from_secs(2);
    assert!(apart(one.expires, made.expires) < bound, "{one:?} {made:?}, read {between:?} apart");
    assert_eq!(
        yori_client::Invite { expires: made.expires, ..one.clone() },
        made.clone(),
        "listed, never with its code"
    );
    // An invite never makes an owner.
    let owner =
        within("an owner's invite", bob.invite(&started.session, Role::Owner, ten, yori_client::JoinFrom::Networks))
            .await;
    assert!(matches!(&owner, Err(Error::NotAnswered(why)) if why.contains("never an owner")), "{:?}", owner.err());

    // Kai, at the laptop, joins: both see the same six digits.
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("studio listens").to_string();
    let joining = within("joining", kai.join(&code, &at, Some("kai"))).await.unwrap();
    let digits = joining.code().to_string();
    let Some(InviteEvent::JoinRequest { join, name, code: shown, .. }) = within("asked", invitation.next()).await
    else {
        panic!("bob wasn't asked")
    };
    assert_eq!((name.as_str(), shown.as_str()), ("kai", digits.as_str()));
    let me = within("kai's key", kai.key()).await.unwrap();
    assert_eq!(joining.fingerprint(), within("studio's key", bob.key()).await.unwrap().fingerprint);
    invitation.confirm(join, true).unwrap();
    let joined = within("joined", joining.confirm(true)).await.unwrap();
    assert_eq!(joined.role, Role::Editor);
    assert_eq!(within("bob told", invitation.next()).await, Some(InviteEvent::Joined { join }));
    let ended = within("used up", invitation.next()).await;
    // Told as a value: who joined, as studio calls them.
    assert!(
        matches!(&ended, Some(InviteEvent::Ended(yori_client::InviteEnd::Used { by })) if by == "kai"),
        "{ended:?}"
    );

    // Kai's home dials studio from now on, giving him a role in that session.
    let machines = within("kai's machines", kai.machines()).await.unwrap();
    let [m] = machines.as_slice() else { panic!("{machines:?}") };
    assert_eq!(m, &joined.machine);
    let yori_client::Gives::Sessions(given) = &m.gives else { panic!("{:?}", m.gives) };
    assert_eq!(given[0].role, Role::Editor);
    // And studio trusts him as a member, by his key.
    let trusted = within("who may connect", bob.trust()).await.unwrap();
    assert_eq!(trusted.members.len(), 1);
    assert_eq!((trusted.members[0].name.as_str(), trusted.members[0].fingerprint), ("kai", me.fingerprint));
    // Over the network he sees the session.
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("kai"), &m.name)).await.unwrap();
    let mut list = remote.sessions().await.unwrap();
    until_listed(&mut list, "kai to see the session", |s| running(s, &started.terminal)).await;

    // Removing him says what ends first, then ends exactly that.
    let preview = within("the preview", bob.untrust_preview("kai", None)).await.unwrap();
    assert!(preview.entirely && preview.name == "kai", "{preview:?}");
    assert_eq!(within("still trusted", bob.trust()).await.unwrap().members.len(), 1, "a preview changes nothing");
    let done = within("removing kai", bob.untrust(&preview)).await.unwrap();
    assert!(done.entirely);
    assert!(within("nobody", bob.trust()).await.unwrap().members.is_empty());
    assert!(within("no invites", bob.invites()).await.unwrap().is_empty());
}

/// An invitation outlives the connection it was waited on
/// from. Studio's daemon restarts while Bob's invitation waits: once it
/// answers again the invitation waits on the invite again (`InviteWait`),
/// says nothing ended, and a join with the code is asked about and lets
/// Kai in.
#[tokio::test]
async fn an_invitation_waits_again_after_its_daemon_restarts_and_still_asks_about_a_join() {
    use yori_client::{InviteEvent, Role};
    let (laptop, studio) = (Machine::new(), Machine::new());
    let bob = studio.connect("bob").await;
    let started = start(&bob, &["/bin/cat"]).await;
    let ten = std::time::Duration::from_secs(600);
    let mut invitation =
        within("inviting", bob.invite(&started.session, Role::Viewer, ten, yori_client::JoinFrom::Networks))
            .await
            .unwrap();
    let code = invitation.code().to_string();
    let said = studio.restart();
    assert!(said.contains("restarted onto"), "{said}");
    // Waited on again: the new daemon lists it as waited on.
    eventually(support::WAIT, async || {
        let listed = within("studio's invites", bob.invites()).await;
        if listed.as_ref().is_ok_and(|l| l.len() == 1 && l[0].waiting) { Ok(()) } else { Err(listed) }
    })
    .await
    .unwrap_or_else(|listed| panic!("not waited on again: {listed:?}"));
    let kai = laptop.connect("kai").await;
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("studio listens").to_string();
    let joining = within("joining", kai.join(&code, &at, Some("kai"))).await.unwrap();
    let asked = within("asked after the restart", invitation.next()).await;
    let Some(InviteEvent::JoinRequest { join, code: digits, .. }) = asked else { panic!("not asked, but {asked:?}") };
    assert_eq!(digits, joining.code());
    invitation.confirm(join, true).unwrap();
    within("joined", joining.confirm(true)).await.unwrap();
    assert_eq!(within("told", invitation.next()).await, Some(InviteEvent::Joined { join }));
}

/// An Owner of studio at the laptop
/// invites to studio's session through the laptop's client of studio
/// (`connect_to`), and confirms the join there; then lowers and raises the
/// member's role, the driver stopping at once, and removes them from the
/// session only, all over the network.
#[tokio::test]
async fn an_owner_at_another_machine_invites_changes_a_role_and_removes_over_the_network() {
    use yori_client::{Feature, InviteEvent, Role};
    let (laptop, studio, kai_box) = (Machine::new(), Machine::new(), Machine::new());
    let (_here, bob) = laptop_trusted_by(&laptop, &studio).await;
    let started = start(&bob, &["/bin/cat"]).await;
    let alice = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    assert!(alice.can(Feature::Roles));

    // Alice invites from the laptop: the code is studio's.
    let ten = std::time::Duration::from_secs(600);
    let mut invitation = within(
        "inviting over the network",
        alice.invite(&started.session, Role::Editor, ten, yori_client::JoinFrom::Networks),
    )
    .await
    .unwrap();
    let listed = within("studio's invites", bob.invites()).await.unwrap();
    assert_eq!(listed.len(), 1, "made on studio: {listed:?}");
    assert!(listed[0].waiting, "the laptop's client waits on it");
    let kai_here = kai_box.connect("kai").await;
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("studio listens").to_string();
    let joining = within("joining", kai_here.join(invitation.code(), &at, Some("kai"))).await.unwrap();
    let digits = joining.code().to_string();
    let Some(InviteEvent::JoinRequest { join, name, code, .. }) =
        within("asked at the laptop", invitation.next()).await
    else {
        panic!("alice wasn't asked at the laptop")
    };
    assert_eq!((name.as_str(), code.as_str()), ("kai", digits.as_str()));
    invitation.confirm(join, true).unwrap();
    let joined = within("joined", joining.confirm(true)).await.unwrap();
    assert_eq!(joined.role, Role::Editor);
    assert_eq!(within("alice told", invitation.next()).await, Some(InviteEvent::Joined { join }));

    // Kai drives; Alice lowers him to a viewer from the laptop: he stops at once.
    let kai = within("kai reaching studio", Client::connect_to_with(kai_box.options("kai"), &joined.machine.name))
        .await
        .unwrap();
    let mut pane = attach(&kai, &started.terminal).await;
    pane.attachment.take().unwrap();
    until_driver(&mut pane, Some(true)).await;
    within("lowering kai", alice.set_role("kai", &started.session, Role::Viewer)).await.unwrap();
    until_driver(&mut pane, None).await;
    let trusted = within("who may connect", alice.trust()).await.unwrap();
    assert_eq!(trusted.members[0].sessions[0].role, Role::Viewer);
    let owner = within("an owner's role", alice.set_role("kai", &started.session, Role::Owner)).await;
    assert!(matches!(&owner, Err(Error::NotAnswered(why)) if why.contains("never an owner")), "{owner:?}");
    within("raising kai", alice.set_role("kai", &started.session, Role::Editor)).await.unwrap();
    // A member can't change roles, not even their own.
    let own = within("kai's own role", kai.set_role("kai", &started.session, Role::Editor)).await;
    assert!(matches!(&own, Err(Error::Refused(why)) if why.contains("only an owner")), "{own:?}");

    // Removed from that session only, as previewed, from the laptop.
    let preview = within("the preview", alice.untrust_preview("kai", Some(&started.session))).await.unwrap();
    assert_eq!((preview.watching.len(), preview.driving.len()), (1, 0), "{preview:?}");
    within("removing kai", alice.untrust(&preview)).await.unwrap();
    assert!(within("nobody", alice.trust()).await.unwrap().members.is_empty());
}

/// A pasted machine key: this home dials it from then on,
/// and reaches it once it trusts this home; a key that isn't one, or no
/// address, is refused and changes nothing.
#[tokio::test]
async fn a_machine_added_by_its_pasted_key_is_dialed_and_reached() {
    let (laptop, studio) = (Machine::new(), Machine::new());
    let here = laptop.connect("alice").await;
    let bob = studio.connect("bob").await;
    studio.yori(&["trust", "add", "--device", &key_of(&laptop), "--name", "laptop"]);
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("studio listens").to_string();

    let bad = within("a key that isn't one", here.add_machine("not-a-key", "studio", std::slice::from_ref(&at))).await;
    assert!(matches!(bad, Err(Error::NotAnswered(_))), "{bad:?}");
    let nowhere = within("no address", here.add_machine(&key_of(&studio), "studio", &[])).await;
    assert!(matches!(&nowhere, Err(Error::NotAnswered(why)) if why.contains("address")), "{nowhere:?}");
    assert!(within("nothing added", here.machines()).await.unwrap().is_empty());

    // Pasted with the spaces and newline a copy brings along.
    let pasted = format!("  {}\n", key_of(&studio));
    let added = within("adding studio", here.add_machine(&pasted, "studio", std::slice::from_ref(&at))).await.unwrap();
    let theirs = within("studio's key", bob.key()).await.unwrap();
    assert_eq!((added.name.as_str(), added.fingerprint), ("studio", theirs.fingerprint));
    assert_eq!(added.gives, yori_client::Gives::Owner);
    assert_eq!(within("listing machines", here.machines()).await.unwrap(), vec![added.clone()]);
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    let started = start(&remote, &["/bin/cat"]).await;
    let mut list = bob.sessions().await.unwrap();
    until_listed(&mut list, "bob, at studio, to see it", |s| running(s, &started.terminal)).await;
}

/// The next pairing event.
async fn next_pairing(p: &mut yori_client::Pairing, what: &str) -> PairingEvent {
    within(what, p.next()).await.unwrap_or_else(|| panic!("the pairing ended before {what}"))
}

/// The next pairing event that isn't the other side's yes.
async fn pairing_end(p: &mut yori_client::Pairing) -> PairingEvent {
    loop {
        match next_pairing(p, "the pairing's end").await {
            PairingEvent::PeerConfirmed => {}
            other => return other,
        }
    }
}

#[tokio::test]
async fn two_machines_pair_through_the_client_crate_and_one_then_reaches_the_other() {
    let (laptop, studio) = (Machine::new(), Machine::new());
    let here = laptop.connect("alice").await;
    let bob = studio.connect("bob").await;
    assert!(bob.can(Feature::Pairing));
    // Studio opens a window; the laptop pairs with it at its address.
    let mut window = within("opening a window", bob.open_pairing()).await.unwrap();
    // No code shown yet: there is nothing to answer (never a yes typed ahead).
    assert!(matches!(window.confirm(true), Err(Error::NotAnswered(_))));
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("studio listens with a window open").to_string();
    let mut dial = within("pairing", here.pair(&at, PairWith::default())).await.unwrap();
    let (PairingEvent::Code { peer: theirs, code: shown, both }, PairingEvent::Code { peer: mine, code, .. }) =
        (next_pairing(&mut window, "studio's code").await, next_pairing(&mut dial, "the laptop's code").await)
    else {
        panic!("expected both to be shown a code");
    };
    assert_eq!(shown, code, "both screens show the same code");
    assert!(!both);
    assert_eq!(code.shown().len(), "482 · 913".len());
    assert!(!format!("{code:?}").contains(&code.shown()[..3]), "a code's Debug says nothing of it");
    let (me, them) = (within("a key", here.key()).await.unwrap(), within("a key", bob.key()).await.unwrap());
    assert_eq!((theirs.fingerprint, mine.fingerprint), (me.fingerprint, them.fingerprint));
    window.confirm(true).unwrap();
    dial.confirm(true).unwrap();
    assert!(matches!(pairing_end(&mut window).await, PairingEvent::Paired { .. }));
    let PairingEvent::Paired { name, fingerprint, .. } = pairing_end(&mut dial).await else { panic!("not paired") };
    assert_eq!(fingerprint, them.fingerprint);
    assert!(matches!(next_pairing(&mut window, "the window closing").await, PairingEvent::Closed(_)));
    drop((window, dial));

    // The laptop dials studio now, as one of its owners: online, by key.
    let machines = within("listing machines", here.machines()).await.unwrap();
    assert_eq!(machines.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), [name.as_str()]);
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), &name)).await.unwrap();
    let mut state = remote.state();
    let online = within("online", async {
        loop {
            if let MachineState::Online { rtt, path } = state.now() {
                break (rtt, path);
            }
            state.next().await;
        }
    })
    .await;
    // Straight to its loopback address: no LAN's, which is private.
    let yori_client::Path::Direct { at, lan } = online.1 else { panic!("not direct: {:?}", online.1) };
    assert!(at.ip().is_loopback() && !lan, "{at} {lan}");
    assert_eq!(here.state().now(), MachineState::Local, "this machine's own daemon");
    let started = start(&remote, &["/bin/cat"]).await;
    let mut pane = attach(&remote, &started.terminal).await;
    until_driver(&mut pane, Some(true)).await;
}

#[tokio::test]
async fn nearby_machines_are_those_announcing_on_the_lan() {
    use yori_net::nearby::{LanMsg, LanNearby};
    // A stand-in for the LAN on loopback: it keeps what is announced, and
    // answers a browse with it, at the address the announcer listens at.
    let lan = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let at = lan.local_addr().unwrap();
    let (laptop, studio) = (Machine::on_lan(at), Machine::on_lan(at));
    let here = laptop.connect("alice").await;
    let bob = studio.connect("bob").await;
    let _window = within("opening a window", bob.open_pairing()).await.unwrap();
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let listening = net["listening"][0].as_str().unwrap().to_string();
    let answering = async {
        let mut buf = vec![0u8; 65536];
        let mut announced = None;
        loop {
            let (n, from) = lan.recv_from(&mut buf).await.unwrap();
            match LanMsg::decode(&buf[..n]) {
                Some(LanMsg::Announce(r)) => announced = Some(r),
                Some(LanMsg::Browse { .. }) if announced.is_some() => {
                    let record = announced.clone().unwrap();
                    let list = vec![LanNearby { record, address: listening.clone() }];
                    lan.send_to(&LanMsg::Nearby(list).encode(), from).await.unwrap();
                    return;
                }
                _ => {}
            }
        }
    };
    let (found, ()) = tokio::join!(
        async {
            // Asked until studio's first announcement has been heard.
            loop {
                let found = within("looking nearby", here.nearby()).await.unwrap();
                if !found.is_empty() {
                    break found;
                }
            }
        },
        answering
    );
    let them = within("studio's key", bob.key()).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].name.as_str(), found[0].fingerprint), (them.name.as_str(), them.fingerprint));
    assert_eq!(found[0].addresses, [listening]);
}

/// A daemon that restarts says so as it closes its connections
/// (issue #186), so a machine connected to it dials again without ever
/// saying it is offline, though nothing listens there for a moment and a
/// dial then is refused at once (Linux).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_machine_whose_daemon_restarts_is_dialed_again_and_never_said_to_be_offline() {
    let (laptop, studio) = (Machine::new(), std::sync::Arc::new(Machine::new()));
    let (_here, _bob) = laptop_trusted_by(&laptop, &studio).await;
    studio.keep_port();
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    states_until(&remote, "online", |s| matches!(s, MachineState::Online { .. })).await;
    assert_eq!(remote.reaches_for_tests(), (1, 0), "got in once, never offline");
    let window = yori_proto::timers::get().handshake_time;

    // Until it has got in a second time, on the new daemon.
    let watching = states_until(&remote, "online on the new daemon", |s| {
        matches!(s, MachineState::Online { .. }) && remote.reaches_for_tests().0 == 2
    });
    let (seen, said) = tokio::join!(watching, on_its_own_thread(&studio, Machine::restart));
    assert!(said.contains("restarted"), "{said}");
    // Not offline while it may still be restarting: a handshake's time
    // from when it said so. (A machine loaded enough to take longer over
    // the restart says offline then, as the rule has it, and no sooner.)
    let connecting = seen.iter().find(|(s, _)| !matches!(s, MachineState::Online { .. })).map(|(_, at)| *at);
    let connecting = connecting.unwrap_or_else(std::time::Instant::now);
    let slack = std::time::Duration::from_millis(500);
    for (state, at) in &seen {
        let after = at.saturating_duration_since(connecting);
        assert!(
            !matches!(state, MachineState::Offline { .. }) || after + slack >= window,
            "offline {after:?} after its daemon said it was restarting: {seen:?}"
        );
    }
    let again = eventually(support::WAIT, async || match remote.reaches_for_tests() {
        (2, offline) => Ok(offline),
        other => Err(other),
    });
    again.await.expect("it got in again after the restart");
}

/// The machine's states from now, each with when it was seen, until one
/// that `is` accepts, within 60 s (a state that passes quickly may go
/// unseen).
async fn states_until(
    remote: &Client,
    what: &str,
    is: impl Fn(&MachineState) -> bool,
) -> Vec<(MachineState, std::time::Instant)> {
    let mut state = remote.state();
    let mut seen = vec![(state.now(), std::time::Instant::now())];
    let waited = tokio::time::timeout(std::time::Duration::from_secs(60), async {
        while !is(&seen.last().unwrap().0) {
            let next = state.next().await.expect("the client is kept");
            seen.push((next, std::time::Instant::now()));
        }
    })
    .await;
    assert!(waited.is_ok(), "waiting for {what}: {seen:?}");
    seen
}

/// `act` on `machine` (a blocking `yori` command), on a thread of its own,
/// beside a [`states_until`] on this task. `block_in_place` would hold
/// every future of this task, a `join!`'s other branch too, until `act`
/// returned: each state the client said meanwhile would be timed then, or
/// missed, so a busy machine's slow command would read as the client's
/// timing.
async fn on_its_own_thread<T: Send + 'static>(
    machine: &std::sync::Arc<Machine>,
    act: impl FnOnce(&Machine) -> T + Send + 'static,
) -> T {
    let machine = machine.clone();
    tokio::task::spawn_blocking(move || act(&machine)).await.expect("it ran to its end")
}

/// A daemon that says it restarts and
/// never comes back (here the next one listens on another port, where
/// this client doesn't dial). The machine says connecting while every
/// dial is refused, and offline once a handshake's time has passed since
/// the daemon closed the connection: at that moment, not at whichever
/// dial comes next after it (as built first, 15.75 s for the real 10).
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daemon_that_says_it_restarts_and_never_comes_back_is_offline_when_a_handshakes_time_has_passed() {
    let (laptop, studio) = (Machine::new(), std::sync::Arc::new(Machine::new()));
    let (_here, _bob) = laptop_trusted_by(&laptop, &studio).await;
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    states_until(&remote, "online", |s| matches!(s, MachineState::Online { .. })).await;
    assert_eq!(remote.reaches_for_tests(), (1, 0));
    let window = yori_proto::timers::get().handshake_time;

    let watching = states_until(&remote, "offline", |s| matches!(s, MachineState::Offline { .. }));
    let (seen, said) = tokio::join!(watching, on_its_own_thread(&studio, Machine::restart));
    assert!(said.contains("restarted"), "{said}");
    let states: Vec<&MachineState> = seen.iter().map(|(state, _)| state).collect();
    assert!(
        matches!(states[..], [MachineState::Online { .. }, MachineState::Connecting, MachineState::Offline { .. }]),
        "connecting, then offline, and nothing else: {states:?}"
    );
    let connecting_for = seen[2].1.duration_since(seen[1].1);
    let slack = std::time::Duration::from_millis(1500);
    assert!(connecting_for + slack >= window, "offline after only {connecting_for:?}");
    assert!(connecting_for <= window + slack, "connecting for {connecting_for:?}, past the {window:?} it may");
    assert_eq!(remote.reaches_for_tests(), (1, 1), "said offline once, when the time had passed");
}

/// Only a restart is waited through. A
/// daemon that stops (its service manager's SIGTERM: it closes its
/// connections saying nothing) leaves its machine offline at once, as
/// before: never connecting for a handshake's time.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daemon_that_stops_leaves_its_machine_offline_at_once() {
    let (laptop, studio) = (Machine::new(), std::sync::Arc::new(Machine::new()));
    let (_here, _bob) = laptop_trusted_by(&laptop, &studio).await;
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    states_until(&remote, "online", |s| matches!(s, MachineState::Online { .. })).await;
    let window = yori_proto::timers::get().handshake_time;

    let watching = states_until(&remote, "offline", |s| matches!(s, MachineState::Offline { .. }));
    let (seen, _) = tokio::join!(watching, on_its_own_thread(&studio, Machine::stop_daemon));
    // From the first thing it said after online to offline: at once.
    let took = seen.last().unwrap().1.duration_since(seen[1].1);
    assert!(took < window / 2, "offline only {took:?} after its connection ended: {seen:?}");
}

/// The laptop reaching studio, which trusts it, through a forwarder and at
/// no other address, a terminal attached and driven there.
#[cfg(target_os = "linux")]
async fn reached_through_a_forwarder(
    laptop: &Machine,
    studio: &Machine,
) -> (support::forwarder::Forwarder, Client, Pane) {
    let _bob = studio.connect("bob").await;
    studio.yori(&["trust", "add", "--device", &key_of(laptop), "--name", "laptop"]);
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at: std::net::SocketAddr = net["listening"][0].as_str().unwrap().parse().unwrap();
    let forwarder = support::forwarder::Forwarder::to(at).await;
    laptop.yori(&["machines", "add", "studio", &forwarder.at.to_string(), "--key", &key_of(studio)]);
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    let started = start(&remote, &["/bin/cat"]).await;
    let mut pane = attach(&remote, &started.terminal).await;
    until_driver(&mut pane, Some(true)).await;
    pane.attachment.input("before\r").unwrap();
    pane.until_shows("before").await;
    (forwarder, remote, pane)
}

/// Wait, at most 30 s, until the machine is in a state `is` accepts;
/// every state seen on the way (some may pass unseen).
#[cfg(target_os = "linux")]
async fn until_state(remote: &Client, what: &str, is: impl Fn(&MachineState) -> bool) -> Vec<MachineState> {
    let mut state = remote.state();
    let mut seen = vec![state.now()];
    let waited = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while !is(seen.last().unwrap()) {
            seen.push(state.next().await.expect("the client is kept"));
        }
    })
    .await;
    assert!(waited.is_ok(), "waiting for {what}: {seen:?}");
    seen
}

/// Whether `pane` was ever told its client was reconnecting.
#[cfg(target_os = "linux")]
fn reconnected(pane: &Pane) -> bool {
    pane.seen.iter().any(|seen| matches!(seen, Seen::Other(Event::Reconnecting)))
}

/// Wait, at most 30 s, until the client's doubts are counted as `want`
/// says (kept, replaced, ended, left).
#[cfg(target_os = "linux")]
async fn until_doubts(remote: &Client, want: (u64, u64, u64, u64)) {
    let counted = eventually(std::time::Duration::from_secs(30), async || match remote.doubts() {
        doubts if doubts == want => Ok(()),
        other => Err(other),
    });
    let counted = counted.await;
    assert!(counted.is_ok(), "doubts kept, replaced, ended, left: {counted:?}, not {want:?}");
}

/// A connected machine whose port starts
/// answering "port unreachable" (its daemon is gone) is offline, never
/// "not answering"; its connection is ended once a fresh dial has been
/// told the same, not on the machine's word alone, and it is dialed
/// again from then on, as after any end.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_machine_that_stops_listening_is_offline_and_its_connection_ends_once_a_dial_is_refused_too() {
    let (laptop, studio) = (Machine::new(), Machine::new());
    let _here = laptop.connect("alice").await;
    let (forwarder, remote, mut pane) = reached_through_a_forwarder(&laptop, &studio).await;
    assert!(matches!(remote.state().now(), MachineState::Online { .. }));

    forwarder.refuses(true);
    let seen = until_state(&remote, "offline", |s| matches!(s, MachineState::Offline { .. })).await;
    assert!(!seen.contains(&MachineState::NotAnswering), "{seen:?}");
    let Some(MachineState::Offline { silent, last_seen, .. }) = seen.last() else { unreachable!() };
    assert!(*silent && last_seen.is_some(), "just not there, and seen a moment ago: {seen:?}");
    // Its connection ended because a fresh dial was refused as well.
    until_doubts(&remote, (0, 0, 1, 0)).await;

    // It listens again: reached again, and the terminal is still hers.
    forwarder.refuses(false);
    until_state(&remote, "online again", |s| matches!(s, MachineState::Online { .. })).await;
    until_driver(&mut pane, Some(true)).await;
    pane.attachment.input("after\r").unwrap();
    pane.until_shows("after").await;
}

/// "port unreachable" isn't authenticated,
/// so one that isn't true (forged from anywhere; here told to the client
/// as the transport would tell it) ends nothing. A fresh dial reaches the
/// daemon the connection reaches, as the daemon itself says (it goes on
/// from where this client is), so the connection is kept, whichever of
/// the two is quicker: nothing is attached again, and it cost one dial.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_port_unreachable_that_isnt_true_keeps_the_connection_and_costs_one_dial() {
    let (laptop, studio) = (Machine::new(), Machine::new());
    let _here = laptop.connect("alice").await;
    let (_forwarder, remote, mut pane) = reached_through_a_forwarder(&laptop, &studio).await;
    assert_eq!(remote.dials_for_tests(), 1);

    for told in 1..=3 {
        remote.told_not_listening_for_tests();
        until_doubts(&remote, (told, 0, 0, 0)).await;
        until_state(&remote, "online again", |s| matches!(s, MachineState::Online { .. })).await;
        assert_eq!(remote.dials_for_tests(), 1 + told, "one dial for each, and no other");
    }
    // On the connection it had: typed and shown, with nothing attached again.
    pane.attachment.input("after\r").unwrap();
    pane.until_shows("after").await;
    assert!(!reconnected(&pane), "{:?}", pane.seen);
}

/// One that isn't true while the network
/// is cut. The fresh dial hears nothing either, which shows nothing: the
/// connection is left to its own timers, as if nothing had been said, and
/// not ended when the dial's handshake time runs out (it used to be, and
/// keys typed into it were lost). The machine says offline meanwhile, and
/// keys typed then are bounded as while it isn't answering; what was
/// typed within the bound arrives once the network is back, on the same
/// connection.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_port_unreachable_while_the_network_is_cut_leaves_the_connection_to_its_timers() {
    let (laptop, studio) = (Machine::new(), Machine::new());
    let _here = laptop.connect("alice").await;
    let (forwarder, remote, mut pane) = reached_through_a_forwarder(&laptop, &studio).await;

    forwarder.quiet(true);
    remote.told_not_listening_for_tests();
    until_state(&remote, "offline at once", |s| matches!(s, MachineState::Offline { .. })).await;
    assert_eq!(remote.doubts(), (0, 0, 0, 0), "nothing is decided while nothing is heard");
    // In doubt: keys go, up to the bound, and no further.
    pane.attachment.input("typed-in-doubt\r").unwrap();
    assert_eq!(pane.attachment.input("x".repeat((64 << 10) + 1)), Err(Error::KeysNotSent));
    // The fresh dial gives up, having heard nothing: left as it was.
    until_doubts(&remote, (0, 0, 0, 1)).await;
    assert_eq!(remote.dials_for_tests(), 2);

    forwarder.quiet(false);
    until_state(&remote, "online again", |s| matches!(s, MachineState::Online { .. })).await;
    pane.until_shows("typed-in-doubt").await;
    assert!(!reconnected(&pane), "{:?}", pane.seen);
    assert_eq!(remote.dials_for_tests(), 2, "never dialed again: the connection lived");
    assert_eq!(remote.doubts(), (0, 0, 0, 1));
}

/// The hint, and a fresh dial that
/// reaches another daemon than the connection does (the machine's daemon
/// crashed and was started again, and the connection, to the dead one,
/// hears nothing). The daemon says so itself (it answers with a fresh
/// snapshot), and the fresh connection takes the old one's place as it
/// is: nothing is dialed a third time.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_fresh_dial_that_reaches_another_daemon_takes_the_connections_place_with_no_third_dial() {
    let (laptop, studio) = (Machine::new(), Machine::new());
    let _here = laptop.connect("alice").await;
    let _bob = studio.connect("bob").await;
    studio.yori(&["trust", "add", "--device", &key_of(&laptop), "--name", "laptop"]);
    studio.keep_port();
    let (forwarder, remote, mut pane) = reached_through_a_forwarder(&laptop, &studio).await;
    assert_eq!(remote.dials_for_tests(), 1);

    // The connection's own path dies with the daemon: it hears nothing
    // of the next one (which would otherwise tell it to go away).
    forwarder.cuts_the_senders_so_far();
    studio.kill_daemon();
    let _bob = studio.connect("bob").await;
    remote.told_not_listening_for_tests();
    until_doubts(&remote, (0, 1, 0, 0)).await;
    until_state(&remote, "online on the new daemon", |s| matches!(s, MachineState::Online { .. })).await;
    assert_eq!(remote.dials_for_tests(), 2, "the fresh dial is the connection: no third");
    // Attached again there, and hers.
    pane.until("the redraw after", |e| matches!(e, Event::Redraw(_))).await;
    until_driver(&mut pane, Some(true)).await;
    pane.attachment.input("after\r").unwrap();
    pane.until_shows("after").await;
    assert_eq!(remote.dials_for_tests(), 2);
}

/// A command line connection of its own
/// (`yori invite --on`, which waits up to an hour) follows the same rule
/// (`reach::end_if_not_listening`): its machine's word ends nothing, and
/// it ends once a fresh dial is told the same.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_command_lines_connection_ends_once_a_fresh_dial_is_refused_too_and_never_on_a_word_alone() {
    use yori_net::quic::{ALPN, Dialer, Ended, Listener, Timers};
    let key = yori_net::DeviceKey::generate().unwrap();
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut listener = Listener::on(socket, &key, Timers::default(), std::sync::Arc::new(|_| {}), None).unwrap();
    let forwarder = support::forwarder::Forwarder::to(listener.local_addr()).await;
    let timers = Timers { keepalive: std::time::Duration::from_millis(100), ..Timers::default() };
    let dialer = Dialer::new(yori_net::DeviceKey::generate().unwrap(), timers);
    let at = vec![forwarder.at.to_string()];
    let machine =
        yori_client::reach::dial::Dialed { name: "studio".into(), key: key.public(), addresses: at, relay: None };
    let (dialed, arrived) =
        tokio::join!(machine.dial(&dialer, ALPN), async { within("accepting", listener.accept()).await.unwrap() });
    let dialed = dialed.unwrap();
    let rule = yori_client::reach::end_if_not_listening(dialed.path(), dialer, machine);
    let rule = tokio::spawn(rule);

    // A word that isn't true: a fresh dial gets in, and nothing ends.
    dialed.path().told_not_listening();
    let spare = within("the fresh dial arriving", listener.accept()).await.unwrap();
    assert_eq!(within("the fresh dial closed again", spare.closed()).await, Ended::Closed);
    assert_eq!(dialed.ended(), None);

    // Its daemon gone: the port refuses, a fresh dial is refused too.
    forwarder.refuses(true);
    assert_eq!(within("its end", dialed.closed()).await, Ended::NotRunning);
    within("the rule ending with it", rule).await.unwrap();
    drop(arrived);
}

/// A command line connection with no home
/// to tell is looked at all the same (`reach::keep_looking`), so while its
/// machine isn't answering each look sends a probe, as a client's does:
/// the packet that is acknowledged once the network is back. Looked at by
/// nobody, it sends none.
#[tokio::test]
async fn a_command_lines_connection_with_no_home_to_tell_is_looked_at_and_probes_while_not_answering() {
    use yori_net::quic::{ALPN, Dialer, Listener, Timers};
    yori_proto::timers::use_short();
    let t = yori_proto::timers::get();
    let key = yori_net::DeviceKey::generate().unwrap();
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut listener = Listener::on(socket, &key, Timers::default(), std::sync::Arc::new(|_| {}), None).unwrap();
    let forwarder = support::forwarder::Forwarder::to(listener.local_addr()).await;
    let dialer = Dialer::new(yori_net::DeviceKey::generate().unwrap(), Timers::default());
    let at = vec![forwarder.at.to_string()];
    let expect = yori_net::tls::Expect::Key(key.public());
    let (dialed, arrived) = tokio::join!(dialer.dial("studio", &at, expect, ALPN), async {
        within("accepting", listener.accept()).await.unwrap()
    });
    let dialed = dialed.unwrap();
    let probes = |path: &yori_net::quic::Path| path.stats().frame_tx.max_data;

    // Nobody looking: an outage past not answering and two looks, and
    // nothing asks to be acknowledged.
    let outage = t.not_answering + 2 * t.hearing_every + std::time::Duration::from_millis(500);
    let before = probes(&dialed.path());
    forwarder.quiet(true);
    tokio::time::sleep(outage).await;
    assert_eq!(probes(&dialed.path()), before, "a probe with nobody looking");
    forwarder.quiet(false);

    // Looked at: once it hears its machine again, the same outage sends
    // a probe at each look past not answering.
    let looking = tokio::spawn(yori_client::reach::keep_looking(dialed.path()));
    tokio::time::sleep(t.keepalive + 2 * t.hearing_every).await;
    let before = probes(&dialed.path());
    forwarder.quiet(true);
    tokio::time::sleep(outage).await;
    assert!(probes(&dialed.path()) > before, "no probe while not answering");
    forwarder.quiet(false);

    // It looks for as long as the connection lasts, and no longer.
    dialed.close();
    within("the looking ending with the connection", looking).await.unwrap();
    drop(arrived);
}

/// A watch is told a machine as the LAN
/// says it, with nothing asked again; when the connection to the daemon
/// ends, what it found is gone, and the watch goes on by itself once the
/// daemon answers again.
#[tokio::test]
async fn a_watch_is_told_each_machine_nearby_as_it_announces_and_goes_on_after_the_daemon_is_away() {
    use yori_client::NearbyEvent;
    use yori_net::nearby::{LanMsg, LanNearby, LanRecord};
    // A stand-in for the LAN on loopback: it keeps what is announced and
    // who watches, and tells the watch at once whenever either changes.
    let lan = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let at = lan.local_addr().unwrap();
    let (laptop, studio) = (Machine::on_lan(at), Machine::on_lan(at));
    let here = laptop.connect("alice").await;
    let bob = studio.connect("bob").await;
    let them = within("studio's key", bob.key()).await.unwrap();
    // Where studio listens once its window is open: told by the test.
    let (listens, mut listening) = tokio::sync::watch::channel(None::<String>);
    let serving = tokio::spawn(async move {
        let mut buf = vec![0u8; 65536];
        let mut announced: Option<LanRecord> = None;
        let mut watch: Option<(u64, std::net::SocketAddr)> = None;
        loop {
            let said = tokio::select! {
                got = lan.recv_from(&mut buf) => {
                    let (n, from) = got.unwrap();
                    LanMsg::decode(&buf[..n]).map(|m| (m, from))
                }
                changed = listening.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    None
                }
            };
            let before = (announced.clone(), watch);
            let heard = said.is_some();
            match said {
                Some((LanMsg::Announce(r), _)) => announced = Some(r),
                Some((LanMsg::Withdraw { .. }, _)) => announced = None,
                Some((LanMsg::Watch { id, .. }, from)) => watch = Some((id, from)),
                Some((LanMsg::Unwatch { id }, _)) if watch.is_some_and(|(w, _)| w == id) => watch = None,
                // Where it listens became known.
                None => {}
                _ => continue,
            }
            let place = listening.borrow().clone();
            if (before == (announced.clone(), watch) && heard) || watch.is_none() {
                continue;
            }
            let list: Vec<LanNearby> =
                announced.iter().cloned().zip(place).map(|(record, address)| LanNearby { record, address }).collect();
            lan.send_to(&LanMsg::Nearby(list).encode(), watch.unwrap().1).await.unwrap();
        }
    });

    let mut watch = here.watch_nearby().unwrap();
    assert!(here.can(yori_client::Feature::NearbyPushed));
    let mut next = async |what: &str| within(what, watch.next()).await;
    assert_eq!(next("the daemon to watch").await, Some(NearbyEvent::Watching));
    // Studio opens its window: found as it announces, nothing asked for.
    let window = within("opening a window", bob.open_pairing()).await.unwrap();
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let place = net["listening"][0].as_str().unwrap().to_string();
    listens.send(Some(place.clone())).unwrap();
    let found = yori_client::Nearby { name: them.name.clone(), fingerprint: them.fingerprint, addresses: vec![place] };
    assert_eq!(next("studio to be found").await, Some(NearbyEvent::Found(found.clone())));

    // The laptop's daemon is away: what it found is gone. Back, it
    // watches again by itself, and studio is found again.
    here.hold_disconnected(true);
    assert_eq!(next("the daemon said away").await, Some(NearbyEvent::Away));
    here.hold_disconnected(false);
    assert_eq!(next("the daemon to watch again").await, Some(NearbyEvent::Watching));
    assert_eq!(next("studio to be found again").await, Some(NearbyEvent::Found(found)));

    // Studio's window closes: it announces no longer, and is gone.
    drop(window);
    assert_eq!(next("studio gone").await, Some(NearbyEvent::Gone(them.fingerprint)));
    serving.abort();
}

#[tokio::test]
async fn while_a_machine_is_not_answering_at_most_64_kib_of_keys_go_and_they_arrive_if_it_heals() {
    let (laptop, studio) = (Machine::new(), Machine::new());
    let (_here, _bob) = laptop_trusted_by(&laptop, &studio).await;
    // The laptop reaches studio through a forwarder that can go quiet.
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at: std::net::SocketAddr = net["listening"][0].as_str().unwrap().parse().unwrap();
    let forwarder = support::forwarder::Forwarder::to(at).await;
    laptop.yori(&["machines", "add", "studio", &forwarder.at.to_string(), "--key", &key_of(&studio)]);
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    let started = start(&remote, &["/bin/cat"]).await;
    let mut pane = attach(&remote, &started.terminal).await;
    until_driver(&mut pane, Some(true)).await;
    pane.attachment.input("before\r").unwrap();
    pane.until_shows("before").await;

    // Nothing comes from studio for not answering (10 s, short in tests):
    // not answering, before the idle timeout ends the connection.
    forwarder.quiet(true);
    let mut state = remote.state();
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while state.now() != MachineState::NotAnswering {
            state.next().await;
        }
    })
    .await
    .expect("not answering after its silence");
    // Up to 64 KiB of keys go on the connection; more are refused, saying so.
    let line = format!("{}\r", "k".repeat(63));
    let last = "blind-ok\r";
    let mut sent = 0;
    while sent + line.len() + last.len() <= 64 << 10 {
        pane.attachment.input(line.clone()).unwrap();
        sent += line.len();
    }
    // The last that fits: shown once it heals, after all the rest.
    pane.attachment.input(last).unwrap();
    // A line as long as the others is more than is left: refused, saying so.
    let refused = format!("refused-too{}\r", "r".repeat(line.len() - 12));
    assert_eq!(pane.attachment.input(refused), Err(Error::KeysNotSent));
    assert_eq!(Error::KeysNotSent.to_string(), "not connected: keys not sent");
    // Its structure is read-only meanwhile: an edit is
    // refused at once, saying why, and never queued.
    let tab = yori_client::Tab {
        id: yori_client::TabId::fresh(),
        root: yori_client::Node::Pane { id: yori_client::PaneId::fresh(), terminal: started.terminal.clone() },
    };
    // Refused while studio is still quiet: an edit queued for the heal
    // would never be answered before it, and `within` would fail.
    match within("an edit refused", remote.arrange(&started.session, yori_client::Arrange::Begin(vec![tab]))).await {
        Err(Error::NotAnswered(why)) => {
            assert_eq!(why, "studio isn't answering: nothing is changed there until it does")
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    let unpin = yori_client::PinEdit::Unpin(yori_client::PinItem::Pin(yori_client::PinId::fresh()));
    let unpinned = within("a pin edit refused", remote.edit_pins(unpin)).await;
    assert!(matches!(unpinned, Err(Error::NotAnswered(ref why)) if why.contains("isn't answering")), "{unpinned:?}");

    // It heals on the same connection: what was passed on arrives, in
    // order; what was refused never does; and typing goes on.
    forwarder.quiet(false);
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !matches!(state.now(), MachineState::Online { .. }) {
            state.next().await;
        }
    })
    .await
    .expect("online again once it is heard");
    pane.until_shows("blind-ok").await;
    pane.attachment.input("after-heal\r").unwrap();
    pane.until_shows("after-heal").await;
    // The edit refused while it wasn't answering was never sent: still no tabs.
    let mut list = remote.sessions().await.unwrap();
    let sessions = until_listed(&mut list, "the session listed", |s| s.iter().any(|x| x.id == started.session)).await;
    let session = sessions.iter().find(|x| x.id == started.session).unwrap();
    assert!(session.structure.tabs.is_empty(), "{:?}", session.structure);
    assert!(!pane.screen.text().contains("refused-too"), "{}", pane.screen.text());
    assert!(!pane.seen_reconnecting(), "the same connection carried it through");
}

/// S-051's outage at the client crate's level: through the harness's shim at
/// 150 ms each way, keys sent into a partition 5 s past not answering (as
/// `yori-net`'s heal tests: long enough for the transport's loss probe to back
/// off), up to the 64 KiB bound, reach the far machine
/// within a few seconds of its being heard again. They are let go into
/// the partition before it heals, as the app's are: what the connection
/// may have in flight is then lost, all of it, and until the transport is
/// told the machine is heard again it sends nothing more until its
/// backed-off loss probe fires, many seconds later.
#[tokio::test]
async fn keys_queued_during_an_outage_reach_a_far_machine_soon_after_it_heals() {
    let (laptop, studio) = (Machine::new(), Machine::new());
    // Studio trusts the laptop, which dials it only through the shim.
    let (_here, _bob) = (laptop.connect("alice").await, studio.connect("bob").await);
    studio.yori(&["trust", "add", "--device", &key_of(&laptop), "--name", "laptop"]);
    let net_json: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at: std::net::SocketAddr = net_json["listening"][0].as_str().unwrap().parse().unwrap();
    let net = yori_scenario::Net::new(1);
    let link = net.link("laptop", "studio").unwrap();
    link.listens_at("studio", at).unwrap();
    link.latency(std::time::Duration::from_millis(150)).unwrap();
    let front = link.address_of("studio").unwrap();
    laptop.yori(&["machines", "add", "studio", &front.to_string(), "--key", &key_of(&studio)]);
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    // As in S-051: a program that reads what's typed and echoes nothing,
    // saying once it has had 64 KiB.
    let reads = "stty raw -echo; echo reading-$((1+1)); head -c 65536 >/dev/null; echo had-$((60+4))k";
    let started = start(&remote, &["/bin/sh", "-c", reads]).await;
    let mut pane = attach(&remote, &started.terminal).await;
    until_driver(&mut pane, Some(true)).await;
    pane.until_shows("reading-2").await;

    link.partition().unwrap();
    let cut = std::time::Instant::now();
    let mut state = remote.state();
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while state.now() != MachineState::NotAnswering {
            state.next().await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "not answering after its silence: {:?}; laptop {:?}, studio {:?}",
            state.now(),
            link.counts("laptop"),
            link.counts("studio")
        )
    });
    // S-051's bound: 8 inputs of 8 KiB go (64 KiB), as the app sends
    // them; the 9th is refused, saying so.
    let input = "q".repeat(8 << 10);
    for _ in 0..8 {
        pane.attachment.input(input.clone()).unwrap();
    }
    assert_eq!(pane.attachment.input(input.clone()), Err(Error::KeysNotSent));

    // The keys go into the partition, filling what may be in flight
    // (about 9 datagrams), before it heals.
    let into = link.counts("laptop").unwrap().cut;
    link.until("laptop", support::WAIT, |c| c.cut >= into + 8).await.unwrap();
    let lasting = yori_proto::timers::get().not_answering + std::time::Duration::from_secs(5);
    tokio::time::sleep_until((cut + lasting).into()).await;
    let before = link.counts("laptop").unwrap();
    let healed = std::time::Instant::now();
    link.heal().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        while !matches!(state.now(), MachineState::Online { .. }) {
            state.next().await;
        }
    })
    .await
    .expect("online again once it is heard");
    let heard = healed.elapsed();
    let shown = tokio::time::timeout(std::time::Duration::from_secs(10), pane.until_shows("had-64k")).await;
    let took = healed.elapsed();
    let after = link.counts("laptop").unwrap();
    let sent = after.arrived - before.arrived;
    eprintln!("arrived {took:?} after healing, heard again after {heard:?}; the laptop sent {sent} datagrams");
    assert!(shown.is_ok(), "the keys never arrived; the laptop sent {sent} datagrams after healing ({after:?})");
    assert!(
        took < heard + std::time::Duration::from_secs(2),
        "arrived {took:?} after healing, heard again after {heard:?}; the laptop sent {sent} datagrams"
    );
}

#[tokio::test]
async fn each_terminals_foreground_program_is_listed_and_follows_what_runs() {
    // The daemon says what runs in each terminal's
    // foreground, by name; the app matches it to the catalog.
    let m = Machine::new();
    let client = m.connect("alice").await;
    if !client.can(Feature::Program) {
        return;
    }
    let mut list = client.sessions().await.unwrap();
    let started = start(&client, &["/bin/sh", "-i"]).await;
    let runs = |name: &'static str| {
        let id = started.terminal.clone();
        move |s: &[yori_client::Session]| {
            find(s, &id).and_then(|t| t.program.as_ref()).is_some_and(|p| p.name == name && p.script.is_none())
        }
    };
    until_listed(&mut list, "the shell to be its program", runs("sh")).await;
    let mut pane = attach(&client, &started.terminal).await;
    until_driver(&mut pane, Some(true)).await;
    pane.attachment.input("sleep 30\r").unwrap();
    until_listed(&mut list, "sleep to be its program", runs("sleep")).await;
    pane.attachment.input("\x03").unwrap();
    until_listed(&mut list, "the shell to be its program again", runs("sh")).await;
    // A shell that never reports its
    // folder (OSC 7), started with none given, is listed in the folder
    // its foreground process is in, and follows a `cd`.
    let id = started.terminal.clone();
    let in_folder = move |s: &[yori_client::Session]| find(s, &id).and_then(|t| t.folder.clone());
    let listed = in_folder.clone();
    until_listed(&mut list, "a folder to be listed", move |s| listed(s).is_some()).await;
    let there = m.home.canonicalize().unwrap();
    pane.attachment.input(format!("cd '{}'\r", there.display())).unwrap();
    let want = there.clone();
    until_listed(&mut list, "the folder to follow the cd", move |s| in_folder(s).as_ref() == Some(&want)).await;
}

#[tokio::test]
async fn a_sessions_tabs_and_splits_and_the_machines_pins_are_kept_by_the_daemon_for_every_client() {
    use yori_client::{Arrange, Axis, Node, PaneId, PinEdit, PinId, Pinned, SplitId, Tab, TabId};
    let m = Machine::new();
    let laptop = m.connect("alice").await;
    assert!(laptop.can(Feature::Structure));
    let first = start(&laptop, &["/bin/cat"]).await;
    let mut list = laptop.sessions().await.unwrap();
    let sessions = until_listed(&mut list, "the terminal to be listed", |s| find(s, &first.terminal).is_some()).await;
    let session = sessions.iter().find(|s| s.id == first.session).unwrap();
    assert!(session.structure.tabs.is_empty(), "no tabs before an app opens it");
    // Only a shared session's tabs are its machine's: Kai
    // joins it.
    let (_kai_home, _kai) = member(&m, &laptop, &first.session, "kai").await;
    until_listed(&mut list, "the session to be shared", |s| {
        s.iter().any(|x| x.id == first.session && x.shared == Some(true))
    })
    .await;
    // Its first tab, then a split with a second terminal: each call
    // returns once the list shows it.
    let (tab, pane) = (TabId::fresh(), PaneId::fresh());
    let begin = Arrange::Begin(vec![Tab { id: tab, root: Node::Pane { id: pane, terminal: first.terminal.clone() } }]);
    within("opening the session", laptop.arrange(&first.session, begin)).await.unwrap();
    let what = StartTerminal {
        session: Some(first.session.clone()),
        folder: None,
        command: Some(vec!["/bin/cat".into()]),
        size: SIZE,
        keep: Some(false),
        conversation: None,
    };
    let second = within("starting another", laptop.start(what)).await.unwrap();
    let new = PaneId::fresh();
    let split =
        Arrange::Split { pane, axis: Axis::Down, split: SplitId::fresh(), new, terminal: second.terminal.clone() };
    within("splitting", laptop.arrange(&first.session, split)).await.unwrap();
    // Answered once the list has it: no waiting for it after.
    let ours = list.now().into_iter().find(|x| x.id == first.session).unwrap().structure;
    assert_eq!(ours.pane_of(&second.terminal), Some(new));
    // An edit another client undoes at once still returns on its answer,
    // never waiting for a list that no longer shows it.
    let other = m.connect("alice").await;
    let mut theirs = other.sessions().await.unwrap();
    for round in 0..5 {
        let tab = TabId::fresh();
        let add = Arrange::AddTab {
            tab,
            pane: PaneId::fresh(),
            terminal: third_terminal(&laptop, &first).await,
            before: None,
        };
        let undo = async {
            until_listed(&mut theirs, "the tab to reach the other client", |s| {
                s.iter().any(|x| x.structure.tabs.iter().any(|t| t.id == tab))
            })
            .await;
            other.arrange(&first.session, Arrange::CloseTab(tab)).await.unwrap();
        };
        let started = std::time::Instant::now();
        let (added, ()) = tokio::join!(laptop.arrange(&first.session, add), undo);
        added.unwrap();
        // Waiting for the list would take the client's whole 10 s wait
        // for a change to be listed (`LISTED_WAIT`), every round.
        let took = started.elapsed();
        assert!(took < std::time::Duration::from_secs(10), "round {round} waited for the list: {took:?}");
    }
    // Another client of the machine sees exactly that, as its daemon keeps it.
    let desktop = m.connect("alice").await;
    let mut theirs = desktop.sessions().await.unwrap();
    let seen = until_listed(&mut theirs, "the split to reach another client", |s| {
        s.iter().find(|x| x.id == first.session).is_some_and(|x| x.structure.pane_of(&second.terminal) == Some(new))
    })
    .await;
    assert_eq!(seen.iter().find(|x| x.id == first.session).unwrap().structure, ours);
    // An edit that no longer fits is refused with the daemon's reason.
    within("closing the pane", desktop.arrange(&first.session, Arrange::ClosePane(new))).await.unwrap();
    let late = Arrange::SetRatio { split: SplitId::fresh(), ratio: yori_client::Ratio::EVEN };
    match within("a ratio of a split never made", laptop.arrange(&first.session, late)).await {
        Err(Error::Refused(why)) => assert!(why.starts_with("there is no split"), "{why}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    // Pins: an Owner of the machine is sent them, and every client sees one.
    let folder = m.home.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    assert_eq!(laptop.pins().now().map(|p| p.pinned), Some(Vec::new()));
    let pin = PinId::fresh();
    within("pinning", laptop.edit_pins(PinEdit::Pin { pin, folder: folder.clone(), before: None })).await.unwrap();
    let resolved = std::fs::canonicalize(&folder).unwrap();
    let pinned = |p: Option<yori_client::Pins>| {
        p.is_some_and(|p| matches!(p.pinned.as_slice(), [Pinned::Pin(x)] if x.id == pin && x.folder == resolved))
    };
    let mut on_desktop = desktop.pins();
    while !pinned(on_desktop.now()) {
        within("the pin to reach another client", on_desktop.next()).await.expect("the client shut down");
    }
    for t in [first.terminal, second.terminal] {
        within("ending", laptop.end(&t)).await.unwrap();
    }
}

#[tokio::test]
async fn a_member_who_leaves_for_good_gives_up_the_role_and_one_removed_is_told_at_once() {
    use yori_client::{InviteEvent, Role};
    let (laptop, studio) = (Machine::new(), Machine::new());
    let kai = laptop.connect("kai").await;
    let bob = studio.connect("bob").await;
    let pair = start(&bob, &["/bin/cat"]).await;
    let other = start(&bob, &["/bin/cat"]).await;
    let ten = std::time::Duration::from_secs(600);
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap_or_default();
    let mut machine = None;
    // Kai joins both sessions, each with a key code of its own.
    for session in [&pair.session, &other.session] {
        let mut invitation =
            within("inviting", bob.invite(session, Role::Viewer, ten, yori_client::JoinFrom::Networks)).await.unwrap();
        let code = invitation.code().to_string();
        let net: serde_json::Value = match net["listening"][0].as_str() {
            Some(_) => net.clone(),
            None => serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap(),
        };
        let at = net["listening"][0].as_str().expect("studio listens").to_string();
        let joining = within("joining", kai.join(&code, &at, Some("kai"))).await.unwrap();
        let Some(InviteEvent::JoinRequest { join, .. }) = within("asked", invitation.next()).await else {
            panic!("bob wasn't asked")
        };
        invitation.confirm(join, true).unwrap();
        machine = Some(within("joined", joining.confirm(true)).await.unwrap().machine);
    }
    let m = machine.unwrap();
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("kai"), &m.name)).await.unwrap();
    assert!(remote.can(Feature::LeaveForGood));
    let mut list = remote.sessions().await.unwrap();
    until_listed(&mut list, "kai to see both", |s| running(s, &pair.terminal) && running(s, &other.terminal)).await;

    // Leaving pair for good gives up his role there, and only there: the
    // daemon keeps no grant to come back with.
    within("leaving for good", remote.leave_for_good(&pair.session)).await.unwrap();
    let trusted = within("who may connect", bob.trust()).await.unwrap();
    assert_eq!(trusted.members.len(), 1);
    assert_eq!(trusted.members[0].sessions.len(), 1, "{:?}", trusted.members[0]);
    until_listed(&mut list, "pair gone from kai's list", |s| !running(s, &pair.terminal)).await;
    // Bob, an owner of studio, has nothing to give up.
    let owner = within("an owner", bob.leave_for_good(&other.session)).await;
    assert!(matches!(&owner, Err(Error::Refused(why)) if why.contains("no access to give up")), "{owner:?}");

    // Removed altogether, his client is told at once, by the close itself,
    // though studio, with nobody left to let in, stops listening: no
    // dialing in vain.
    let mut pane = attach(&remote, &other.terminal).await;
    let preview = within("the preview", bob.untrust_preview("kai", None)).await.unwrap();
    within("removing kai", bob.untrust(&preview)).await.unwrap();
    let mut state = remote.state();
    let told = within("told", async {
        loop {
            if let MachineState::NotTrusted { why } = state.now() {
                break why;
            }
            state.next().await;
        }
    })
    .await;
    assert!(told.contains("your key"), "{told}");
    // His pane isn't left reconnecting: it is detached, saying his access
    // was removed.
    let removed = format!("your access to {} was removed", m.name);
    pane.until("detached, saying so", |e| matches!(e, Event::Detached(Some(why)) if *why == removed)).await;
    // His home keeps what studio said: a client of it made now is told so
    // at once, in studio's words, and never dials it (dialing studio now
    // would get no answer at all); so is `yori machines`.
    let again = within("reaching studio again", Client::connect_to_with(laptop.options("kai"), &m.name)).await;
    assert!(matches!(&again, Err(Error::NotTrusted(why)) if why.contains("your key")), "{:?}", again.err());
    let listed = laptop.yori(&["machines", "--no-check"]);
    assert!(listed.contains("doesn't trust this machine") && !listed.contains("offline"), "{listed}");
    // Joining again records it again: it may trust this home now.
    let mut invitation =
        within("inviting again", bob.invite(&other.session, Role::Viewer, ten, yori_client::JoinFrom::Networks))
            .await
            .unwrap();
    let code = invitation.code().to_string();
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("studio listens for the invite").to_string();
    let joining = within("joining again", kai.join(&code, &at, Some("kai"))).await.unwrap();
    let Some(InviteEvent::JoinRequest { join, .. }) = within("asked again", invitation.next()).await else {
        panic!("bob wasn't asked")
    };
    invitation.confirm(join, true).unwrap();
    within("joined again", joining.confirm(true)).await.unwrap();
    let back = within("reaching studio once joined again", Client::connect_to_with(laptop.options("kai"), &m.name));
    assert!(back.await.is_ok(), "joined again, studio is dialed again");
}

#[tokio::test]
async fn a_machine_that_takes_the_connection_and_says_nothing_holds_no_dial_up() {
    // A peer that completes the QUIC handshake and then never greets is
    // given up on within a bound, and the dial's permit goes once its
    // handshake is done, so with one permit another machine is still
    // reached meanwhile.
    let (laptop, studio) = (Machine::new(), Machine::new());
    let _here = laptop.connect("alice").await;
    let _bob = studio.connect("bob").await;
    studio.yori(&["trust", "add", "--device", &key_of(&laptop), "--name", "laptop"]);
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("studio listens").to_string();
    laptop.yori(&["machines", "add", "studio", &at, "--key", &key_of(&studio)]);
    // The mute machine: takes the connection and its stream, says nothing.
    let mute_key = yori_net::DeviceKey::generate().unwrap();
    let mut mute = yori_net::quic::Listener::bind(
        "127.0.0.1:0".parse().unwrap(),
        &mute_key,
        yori_net::quic::Timers::default(),
        std::sync::Arc::new(|_| {}),
        None,
    )
    .unwrap();
    let mute_at = mute.local_addr().to_string();
    // Said once a dial's handshake is done and its stream taken.
    let (taken, mut first_taken) = tokio::sync::mpsc::unbounded_channel();
    let silent = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Some(conn) = mute.accept().await {
            if let Ok(stream) = conn.accept_stream(std::time::Duration::from_secs(30)).await {
                held.push((conn, stream));
                let _ = taken.send(());
            }
        }
    });
    laptop.yori(&["machines", "add", "mute", &mute_at, "--key", &mute_key.public().to_string()]);

    let mut options = laptop.options("alice");
    options.dialing = Some(std::sync::Arc::new(tokio::sync::Semaphore::new(1)));
    let dialing_mute = tokio::spawn(Client::connect_to_with(options.clone(), "mute"));
    // The mute dial takes the one permit first, and finishes its handshake.
    within("the mute machine dialed", first_taken.recv()).await.unwrap();
    let studio_client = within("reaching studio meanwhile", Client::connect_to_with(options, "studio")).await;
    assert!(studio_client.is_ok(), "{:?}", studio_client.err());
    // The mute dial lets go of its permit only once it gives up (after
    // 10 s of nothing): studio, reached first, never waited for it.
    assert!(!dialing_mute.is_finished(), "studio waited for the mute machine's permit");
    let given_up = tokio::time::timeout(std::time::Duration::from_secs(20), dialing_mute).await.unwrap().unwrap();
    assert!(matches!(&given_up, Err(Error::NoDaemon(why)) if why.contains("said nothing")), "{:?}", given_up.err());
    silent.abort();
}

#[tokio::test]
async fn a_machine_sending_a_big_snapshot_slowly_but_steadily_is_waited_for() {
    // The answer to the subscription is given up on only once nothing has
    // come for 10 s (the answer wait: short in tests), never because it is
    // long. A peer greets, then sends about 1 MiB of snapshot in pieces
    // over half a second more than that bound: the client still connects.
    let laptop = Machine::new();
    let bound = yori_proto::timers::get().answer_wait;
    let _here = laptop.connect("alice").await;
    let slow_key = yori_net::DeviceKey::generate().unwrap();
    let mut slow = yori_net::quic::Listener::bind(
        "127.0.0.1:0".parse().unwrap(),
        &slow_key,
        yori_net::quic::Timers::default(),
        std::sync::Arc::new(|_| {}),
        None,
    )
    .unwrap();
    let slow_at = slow.local_addr().to_string();
    let sessions: Vec<yori_proto::SessionInfo> = (0..14_000u64)
        .map(|i| yori_proto::SessionInfo {
            id: i + 1,
            name: format!("session-{i:05}-{}", "x".repeat(64)),
            members: Vec::new(),
            terminals: Vec::new(),
            structure: Default::default(),
            role: None,
            shared: false,
        })
        .collect();
    let peer = tokio::spawn(async move {
        let conn = slow.accept().await.expect("a connection");
        use tokio::io::AsyncWriteExt as _;
        let (mut send, recv) = conn.accept_stream(std::time::Duration::from_secs(10)).await.unwrap();
        let mut rd = yori_proto::reader(recv);
        yori_proto::recv_hello(&mut rd).await.unwrap();
        let welcome = yori_proto::Welcome {
            client_id: 1,
            role: yori_proto::Role::Owner,
            capabilities: yori_proto::CAPABILITIES.iter().map(|c| c.to_string()).collect(),
        };
        yori_proto::send_greeting(&mut yori_proto::writer(&mut send), &yori_proto::Greeting::Welcome(welcome))
            .await
            .unwrap();
        let id = loop {
            let (_, msg) = yori_proto::recv_on::<_, yori_proto::ClientMsg>(&mut rd).await.unwrap().unwrap();
            if let yori_proto::ClientMsg::Subscribe { id, .. } = msg {
                break id;
            }
        };
        let snapshot = yori_proto::ServerMsg::Snapshot { id: Some(id), epoch: 1, seq: 0, sessions, pins: None };
        let mut framed = yori_proto::writer(Vec::new());
        yori_proto::send_on(&mut framed, 0, &snapshot).await.unwrap();
        let bytes = framed.into_inner();
        assert!(bytes.len() > 1 << 20, "{} bytes", bytes.len());
        // Steadily: a piece every half second, the last half a second past
        // the bound after the first, never the bound apart.
        let pieces = (bound.as_millis() / 500 + 2) as usize;
        let piece = bytes.len() / pieces + 1;
        for chunk in bytes.chunks(piece) {
            send.write_all(chunk).await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        // Held open until the test ends.
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        drop((conn, send, rd));
    });
    laptop.yori(&["machines", "add", "slow", &slow_at, "--key", &slow_key.public().to_string()]);
    let started = std::time::Instant::now();
    let reached = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        Client::connect_to_with(laptop.options("alice"), "slow"),
    )
    .await
    .expect("connected within a minute");
    let client = reached.unwrap_or_else(|e| panic!("a slow but steady snapshot was given up on: {e}"));
    assert!(started.elapsed() > bound, "it took longer than the bound, and was waited for");
    assert_eq!(client.sessions().await.unwrap().now().len(), 14_000);
    peer.abort();
}

/// A shell that prints `n` numbered lines, then `printed`, and waits.
fn prints(n: usize) -> Vec<String> {
    let script = format!("i=1; while [ $i -le {n} ]; do echo line-$i; i=$((i+1)); done; echo printed; exec cat");
    vec!["/bin/sh".into(), "-c".into(), script]
}

/// Start [`prints`]`(n)` in a session of its own.
async fn start_printing(client: &Client, n: usize) -> Started {
    let argv = prints(n);
    start(client, &argv.iter().map(String::as_str).collect::<Vec<_>>()).await
}

/// Attach `terminal` with its history, until its redraw.
async fn attach_with_history(client: &Client, terminal: &TerminalId) -> Pane {
    let attachment = within("attaching", client.attach_with_history(terminal, SIZE)).await.expect("attached");
    let mut pane = Pane::new(attachment, SIZE);
    pane.until("the redraw after the history", |e| matches!(e, Event::Redraw(_))).await;
    pane
}

#[tokio::test]
async fn a_pane_attached_with_history_scrolls_back_to_what_was_printed_before() {
    let m = Machine::new();
    let alice = m.connect("alice").await;
    let started = start_printing(&alice, 200).await;
    let mut first = attach(&alice, &started.terminal).await;
    first.until_shows("printed").await;

    let desk = m.connect("desk").await;
    assert!(desk.can(Feature::History));
    let mut pane = attach_with_history(&desk, &started.terminal).await;
    // The size, then the history, then the redraw onto the same screen.
    assert_eq!(pane.seen.first(), Some(&Seen::Other(Event::Size { cols: 80, rows: 24 })), "{}", pane.state());
    let last = pane.seen.iter().rposition(|s| *s == Seen::History).expect("history came");
    assert_eq!(pane.seen.get(last + 1), Some(&Seen::Redraw), "{}", pane.state());
    assert!(pane.seen[1..=last].iter().all(|s| *s == Seen::History), "{}", pane.state());
    let scrollback = pane.screen.scrollback();
    assert!(scrollback.iter().any(|r| r == "line-1"), "{scrollback:?}");
    assert!(scrollback.iter().any(|r| r == "line-150"), "{scrollback:?}");
    assert!(pane.screen.text().contains("printed"), "{}", pane.state());
    // Live output carries on after it.
    driver_is(&mut first, Some(true)).await;
    first.attachment.input("after\r").unwrap();
    pane.until_shows("after").await;

    // A plain attach gets none.
    let other = third_terminal(&alice, &started).await;
    let mut plain = attach(&desk, &other).await;
    plain.until("the redraw", |e| matches!(e, Event::Redraw(_))).await;
    assert!(!plain.seen.contains(&Seen::History), "{}", plain.state());
}

#[tokio::test]
async fn attaching_again_after_a_restart_asks_for_no_history() {
    let m = Machine::new();
    let client = m.connect("alice").await;
    let started = start_printing(&client, 100).await;
    let mut pane = attach_with_history(&client, &started.terminal).await;
    pane.until_shows("printed").await;
    let said = m.restart();
    assert!(said.contains("restarted onto"), "{said}");
    pane.until("reconnecting", |e| *e == Event::Reconnecting).await;
    let from = pane.seen.len();
    pane.until("the redraw after reconnecting", |e| matches!(e, Event::Redraw(_))).await;
    assert!(!pane.seen[from..].contains(&Seen::History), "{}", pane.state());
}

#[tokio::test]
async fn history_comes_from_another_machine_too() {
    let (laptop, studio) = (Machine::new(), Machine::new());
    let (_here, bob) = laptop_trusted_by(&laptop, &studio).await;
    let started = start_printing(&bob, 200).await;
    let mut there = attach(&bob, &started.terminal).await;
    there.until_shows("printed").await;
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    let pane = attach_with_history(&remote, &started.terminal).await;
    let scrollback = pane.screen.scrollback();
    assert!(scrollback.iter().any(|r| r == "line-1"), "{scrollback:?}");
    assert!(pane.screen.text().contains("printed"), "{}", pane.state());
}

/// A repository in `folder` (made with the host's git, its settings kept
/// out), on `main`, with `notes.txt` committed as three lines.
fn a_repository(folder: &std::path::Path) {
    std::fs::create_dir_all(folder).unwrap();
    let run = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(folder)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_AUTHOR_NAME", "a")
            .env("GIT_AUTHOR_EMAIL", "a@example.com")
            .env("GIT_COMMITTER_NAME", "a")
            .env("GIT_COMMITTER_EMAIL", "a@example.com")
            .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
            .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    run(&["init", "-q", "-b", "main"]);
    std::fs::write(folder.join("notes.txt"), "a\nb\nc\n").unwrap();
    run(&["add", "notes.txt"]);
    run(&["commit", "-q", "-m", "first"]);
}

#[tokio::test]
async fn an_exec_runs_on_the_machine_with_its_input_and_says_how_it_ended() {
    // An exec as the daemon runs it, through the client crate.
    let m = Machine::new();
    let client = m.connect("alice").await;
    assert!(client.can(Feature::Exec));
    let exec = yori_client::Exec {
        argv: vec!["/bin/sh".into(), "-c".into(), "cat; echo err >&2; exit 3".into()],
        cwd: None,
        env: vec![],
        stdin: Some(bytes::Bytes::from_static(b"hello\n")),
        timeout: Some(std::time::Duration::from_secs(10)),
    };
    let out = within("an exec", client.exec(exec)).await.unwrap();
    assert_eq!((out.code, out.timed_out), (Some(3), false));
    assert_eq!((&out.stdout[..], &out.stderr[..]), (&b"hello\n"[..], &b"err\n"[..]));
    // More than the channel's credit at once: granted back as it comes.
    let big = yori_client::Exec {
        argv: vec!["/bin/sh".into(), "-c".into(), "head -c 3000000 /dev/zero".into()],
        cwd: None,
        env: vec![],
        stdin: None,
        timeout: None,
    };
    let out = within("a big exec", client.exec(big)).await.unwrap();
    assert_eq!((out.stdout.len(), out.stdout_cut), (1 << 20, true));
}

#[tokio::test]
async fn git_is_read_in_a_folder_on_another_machine_and_a_member_is_refused() {
    // On the terminal's machine, through an exec there,
    // which the daemon allows an Owner of the machine only.
    use yori_client::{GitRead, Role};
    let (laptop, studio) = (Machine::new(), Machine::new());
    let (here, bob) = laptop_trusted_by(&laptop, &studio).await;
    let repo = studio.home.join("api");
    a_repository(&repo);
    std::fs::write(repo.join("notes.txt"), "b\nc\nd\ne\n").unwrap();
    std::fs::create_dir(repo.join("src")).unwrap();
    std::fs::write(repo.join("new.txt"), "new\n").unwrap();
    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    assert!(remote.can(Feature::Exec));
    assert!(within("has git", remote.has_git()).await.unwrap());
    // From a folder inside it too: the same repository.
    for folder in [repo.clone(), repo.join("src")] {
        let read = within("a read", remote.git(&folder)).await.unwrap();
        let GitRead::Repository(s) = read else { panic!("{read:?}") };
        assert_eq!(s.root, repo.canonicalize().unwrap());
        assert_eq!(s.branch.as_deref(), Some("main"));
        assert_eq!((s.added, s.removed), (2, 1), "tracked files only: new.txt doesn't count");
        assert!(s.files.iter().any(|f| f.path == "new.txt" && f.kind == yori_client::git::FileKind::New));
    }
    assert_eq!(within("not a repository", remote.git(&studio.home)).await, Ok(GitRead::NotARepository));
    assert_eq!(within("not a folder", remote.git(&studio.home.join("gone"))).await, Ok(GitRead::NotARepository));
    drop(here);

    // Kai, a Viewer of one of bob's sessions, may run nothing there.
    let kai_home = Machine::new();
    let kai = kai_home.connect("kai").await;
    let pair = start(&bob, &["/bin/cat"]).await;
    let ten = std::time::Duration::from_secs(600);
    let mut invitation =
        within("inviting", bob.invite(&pair.session, Role::Viewer, ten, yori_client::JoinFrom::Networks))
            .await
            .unwrap();
    let code = invitation.code().to_string();
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("studio listens").to_string();
    let joining = within("joining", kai.join(&code, &at, Some("kai"))).await.unwrap();
    let Some(yori_client::InviteEvent::JoinRequest { join, .. }) = within("asked", invitation.next()).await else {
        panic!("bob wasn't asked")
    };
    invitation.confirm(join, true).unwrap();
    let m = within("joined", joining.confirm(true)).await.unwrap().machine;
    let member =
        within("kai reaching studio", Client::connect_to_with(kai_home.options("kai"), &m.name)).await.unwrap();
    let refused = within("a member's read", member.git(&repo)).await;
    assert!(matches!(&refused, Err(Error::Refused(why)) if why.contains("only an owner")), "{refused:?}");
    // Nor read its changes, list its branches, stage or commit.
    let refused = within("a member's changes", member.git_changes(&repo, yori_client::git::Compare::Uncommitted)).await;
    assert!(matches!(&refused, Err(Error::Refused(why)) if why.contains("only an owner")), "{refused:?}");
    let refused = within("a member's branches", member.git_branches(&repo)).await;
    assert!(matches!(&refused, Err(Error::Refused(why)) if why.contains("only an owner")), "{refused:?}");
    let commit = yori_client::git::Write::Commit("theirs".into());
    let refused = within("a member's commit", member.git_write(&repo, &commit)).await;
    assert!(matches!(&refused, Err(Error::Refused(why)) if why.contains("only an owner")), "{refused:?}");
}

#[tokio::test]
async fn the_changes_view_reads_stages_a_hunk_commits_and_switches_branch_on_another_machine() {
    // Each a git exec on the repository's machine.
    use yori_client::git::{ChangesRead, Compare, Write, diff};
    let (laptop, studio) = (Machine::new(), Machine::new());
    let (_here, _bob) = laptop_trusted_by(&laptop, &studio).await;
    let repo = studio.home.join("web");
    a_repository(&repo);
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    // Who commits: the repository's own settings (the host's are kept out).
    git(&["config", "user.name", "alice"]);
    git(&["config", "user.email", "alice@example.invalid"]);
    std::fs::write(repo.join("old.txt"), "old\n").unwrap();
    git(&["add", "old.txt"]);
    git(&["commit", "-q", "-m", "second"]);
    git(&["branch", "feature"]);
    // A modified file with two hunks far apart, a staged rename, a new file.
    let lines: String = (1..=30).map(|i| format!("line {i}\n")).collect();
    std::fs::write(repo.join("notes.txt"), &lines).unwrap();
    git(&["commit", "-q", "-am", "thirty lines"]);
    let changed = lines.replace("line 2\n", "line two\n").replace("line 28\n", "line twenty-eight\n");
    std::fs::write(repo.join("notes.txt"), changed).unwrap();
    git(&["mv", "old.txt", "renamed.txt"]);
    std::fs::write(repo.join("new.txt"), "new\n").unwrap();

    let remote = within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap();
    let read = within("a read", remote.git_changes(&studio.home, Compare::Uncommitted)).await;
    assert_eq!(read, Ok(ChangesRead::NotARepository));
    let read = within("a read", remote.git_changes(&repo, Compare::Uncommitted)).await.unwrap();
    let ChangesRead::Repository(c) = read else { panic!("{read:?}") };
    assert_eq!(c.status.branch.as_deref(), Some("main"));
    assert_eq!(c.staged.len(), 1);
    assert_eq!((c.staged[0].path.as_str(), c.staged[0].change), ("renamed.txt", diff::Change::Renamed));
    let notes = c.unstaged.iter().find(|f| f.path == "notes.txt").expect("notes.txt not staged");
    assert_eq!(notes.hunks.len(), 2, "two hunks, far apart");
    let new = c.unstaged.iter().find(|f| f.path == "new.txt").expect("new.txt");
    assert_eq!((new.change, new.hunks.len()), (diff::Change::New, 1));

    // Stage the first hunk alone: the index has it, the work tree the second.
    let stage = Write::Hunk {
        patch: diff::hunk_patch(notes, 0).unwrap(),
        path: "notes.txt".into(),
        direction: diff::Direction::Stage,
        index_id: notes.old_id.clone().unwrap(),
        work_id: notes.new_id.clone(),
        raw: false,
    };
    within("staging a hunk", remote.git_write(&repo, &stage)).await.unwrap();
    let cached = git(&["diff", "--cached", "--", "notes.txt"]);
    assert!(cached.contains("+line two") && !cached.contains("twenty-eight"), "{cached}");
    // The same hunk again: the index has changed since it was read.
    let again = within("staging it again", remote.git_write(&repo, &stage)).await;
    assert_eq!(again, Err(Error::Refused("changed since it was read: read again".into())));

    // Commit what is staged: the rename and the one hunk, nothing else.
    let id = within("committing", remote.git_write(&repo, &Write::Commit("one hunk\n".into()))).await.unwrap();
    assert_eq!(git(&["log", "-1", "--format=%s%n%h"]), format!("one hunk\n{id}\n"));
    let shown = git(&["show", "--stat", "--format=", "HEAD"]);
    assert!(shown.contains("renamed.txt") && shown.contains("notes.txt") && !shown.contains("new.txt"), "{shown}");
    assert!(git(&["diff"]).contains("+line twenty-eight"), "the other hunk is still not staged");
    let nothing = within("committing nothing", remote.git_write(&repo, &Write::Commit("again".into()))).await;
    assert!(matches!(nothing, Err(Error::Refused(_))), "{nothing:?}");

    // Branches: local ones; a switch whose changed file would be
    // overwritten is refused in git's words and changes nothing.
    let branches = within("branches", remote.git_branches(&repo)).await.unwrap().unwrap();
    let names: Vec<&str> = branches.local.iter().map(|b| b.name.as_str()).collect();
    assert!(names.contains(&"main") && names.contains(&"feature"), "{names:?}");
    assert!(branches.local.iter().any(|b| b.name == "main" && b.current));
    let switch = Write::Switch { branch: "feature".into(), create: false };
    let refused = within("switching", remote.git_write(&repo, &switch)).await;
    assert!(matches!(&refused, Err(Error::Refused(why)) if why.contains("overwritten")), "{refused:?}");
    assert_eq!(git(&["branch", "--show-current"]), "main\n");
    // A new branch from HEAD takes the changes with it.
    let create = Write::Switch { branch: "fix/x".into(), create: true };
    within("creating", remote.git_write(&repo, &create)).await.unwrap();
    assert_eq!(git(&["branch", "--show-current"]), "fix/x\n");
    assert!(git(&["diff"]).contains("twenty-eight"));
    // Branch vs main: what the branch has since its merge base (nothing yet).
    let read = within("branch vs main", remote.git_changes(&repo, Compare::Branch)).await.unwrap();
    let ChangesRead::Repository(c) = read else { panic!("{read:?}") };
    assert_eq!((c.base.as_deref(), c.branch.len()), (Some("main"), 0));
}

#[tokio::test]
async fn an_owner_lists_folders_and_reads_files_whole_or_cut_and_a_stamp_says_when_one_changed() {
    use yori_client::files::{EntryKind, MAX_LISTED, MAX_READ};
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    // Made in the machine's scratch home only.
    let src = studio.home.join("src");
    std::fs::create_dir_all(src.join("deep")).unwrap();
    std::fs::write(src.join("main.rs"), b"fn main() {}\n").unwrap();
    std::fs::write(src.join(".hidden"), b"x").unwrap();
    std::fs::write(src.join("big.log"), vec![b'a'; MAX_READ as usize + 4096]).unwrap();

    // Home itself is the empty path; a folder by its path from home.
    let home = within("listing home", bob.list_folder("")).await.unwrap();
    assert_eq!(home.folder, studio.home.canonicalize().unwrap());
    assert!(home.entries.iter().any(|e| e.name == "src" && e.kind == EntryKind::Folder));
    let listed = within("listing src", bob.list_folder("src")).await.unwrap();
    let names: Vec<&str> = listed.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, [".hidden", "big.log", "deep", "main.rs"], "every entry, hidden ones too, by name");
    assert!(!listed.cut && listed.entries.len() <= MAX_LISTED);

    // A file, whole, with its stamp: the same until it changes.
    let read = within("reading main.rs", bob.read_file("src/main.rs")).await.unwrap();
    assert_eq!((read.bytes.as_ref(), read.cut, read.size), (&b"fn main() {}\n"[..], false, 13));
    assert_eq!(read.path, src.canonicalize().unwrap().join("main.rs"));
    let again = within("reading it again", bob.read_file("src/main.rs")).await.unwrap();
    assert_eq!(again.stamp, read.stamp, "unchanged");
    std::fs::write(src.join("main.rs"), b"fn main() { changed() }\n").unwrap();
    let changed = within("reading it changed", bob.read_file("src/main.rs")).await.unwrap();
    assert_ne!(changed.stamp, read.stamp);
    // A big one: its first 8 MiB, cut, and its whole size said.
    let big = within("reading big.log", bob.read_file(src.join("big.log"))).await.unwrap();
    assert_eq!((big.bytes.len() as u64, big.cut, big.size), (MAX_READ, true, MAX_READ + 4096));

    // A folder isn't read, nor a path that isn't there; nothing is opened.
    let folder = within("reading a folder", bob.read_file("src")).await;
    assert!(matches!(&folder, Err(Error::Refused(why)) if why.contains("list it instead")), "{folder:?}");
    let missing = within("listing what isn't there", bob.list_folder("nope")).await;
    assert!(matches!(missing, Err(Error::Refused(_))), "{missing:?}");
    // And the connection carries on.
    within("reading after", bob.read_file("src/.hidden")).await.unwrap();
}

#[tokio::test]
async fn a_member_at_another_machine_may_neither_list_nor_read_its_files() {
    use yori_client::{InviteEvent, Role};
    let (laptop, studio) = (Machine::new(), Machine::new());
    let kai = laptop.connect("kai").await;
    let bob = studio.connect("bob").await;
    let pair = start(&bob, &["/bin/cat"]).await;
    std::fs::write(studio.home.join("notes.txt"), b"bob's own\n").unwrap();
    let ten = std::time::Duration::from_secs(600);
    let mut invitation =
        within("inviting", bob.invite(&pair.session, Role::Editor, ten, yori_client::JoinFrom::Networks))
            .await
            .unwrap();
    let code = invitation.code().to_string();
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("studio listens").to_string();
    let joining = within("joining", kai.join(&code, &at, Some("kai"))).await.unwrap();
    let Some(InviteEvent::JoinRequest { join, .. }) = within("asked", invitation.next()).await else {
        panic!("bob wasn't asked")
    };
    invitation.confirm(join, true).unwrap();
    let joined = within("joined", joining.confirm(true)).await.unwrap();
    let remote =
        within("reaching studio", Client::connect_to_with(laptop.options("kai"), &joined.machine.name)).await.unwrap();
    let mut list = remote.sessions().await.unwrap();
    until_listed(&mut list, "kai to see pair", |s| running(s, &pair.terminal)).await;

    // An Editor of a session there is no Owner of the machine: the daemon
    // refuses, whatever the client asks (D18).
    let listing = within("listing studio's home", remote.list_folder("")).await;
    assert!(matches!(&listing, Err(Error::Refused(why)) if why.contains("only an owner")), "{listing:?}");
    let read = within("reading studio's notes", remote.read_file("notes.txt")).await;
    assert!(matches!(&read, Err(Error::Refused(why)) if why.contains("only an owner")), "{read:?}");
    // He still sees the session.
    assert!(running(&list.now(), &pair.terminal));
}

/// The next machine list that passes `check`, or the test fails saying
/// what it waited for and what it had.
async fn until_machines(
    list: &mut yori_client::MachineList,
    what: &str,
    check: impl Fn(&[yori_client::Machine]) -> bool,
) -> Vec<yori_client::Machine> {
    let wait = async {
        loop {
            if let Some(now) = list.now().filter(|m| check(m)) {
                return now;
            }
            list.next().await.expect("the client is gone");
        }
    };
    match tokio::time::timeout(support::WAIT, wait).await {
        Ok(found) => found,
        Err(_) => panic!("waited {} s for {what}; the list is {:?}", support::WAIT.as_secs(), list.now()),
    }
}

/// The machines this home dials are kept current without
/// asking: added, renamed and removed at the command line (another client
/// of the same daemon), each is told to this client's list, and one made
/// while it was away once it is back.
#[tokio::test]
async fn the_machine_list_follows_every_change_made_elsewhere_without_asking() {
    let (laptop, studio) = (Machine::new(), Machine::new());
    let here = laptop.connect("alice").await;
    let mut list = here.machine_list();
    until_machines(&mut list, "the first reading: no machines", |m| m.is_empty()).await;
    studio.yori(&["trust", "add", "--device", &key_of(&laptop), "--name", "laptop"]);
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("studio listens").to_string();
    laptop.yori(&["machines", "add", "studio", &at, "--key", &key_of(&studio)]);
    until_machines(&mut list, "studio, added", |m| m.len() == 1 && m[0].name == "studio").await;
    laptop.yori(&["machines", "name", "studio", "atelier"]);
    until_machines(&mut list, "studio, renamed", |m| m.len() == 1 && m[0].name == "atelier").await;
    // Changed while this client is away: told once it is back.
    here.hold_disconnected(true);
    laptop.yori(&["machines", "rm", "atelier", "--yes"]);
    here.hold_disconnected(false);
    until_machines(&mut list, "it, removed while away", |m| m.is_empty()).await;
}

/// An SSH address set through the client crate is
/// in every client's machine list (`Machine::ssh`), one set at the command
/// line too, without asking; a bad one is refused saying why, changing
/// nothing; and one cleared is gone.
#[tokio::test]
async fn an_ssh_address_set_here_or_at_the_command_line_is_in_the_machine_list_and_a_bad_one_changes_nothing() {
    let (laptop, studio) = (Machine::new(), Machine::new());
    let here = laptop.connect("alice").await;
    let mut list = here.machine_list();
    until_machines(&mut list, "the first reading: no machines", |m| m.is_empty()).await;
    let nobody = support::nobody_listening();
    laptop.yori(&["machines", "add", "studio", &nobody.local_addr().unwrap().to_string(), "--key", &key_of(&studio)]);
    until_machines(&mut list, "studio, with no address", |m| m.len() == 1 && m[0].ssh.is_none()).await;
    let at = yori_client::SshAddress { address: "alice@studio".into(), port: Some(2222) };
    within("setting studio's address", here.set_ssh("studio", Some(at.clone()))).await.unwrap();
    until_machines(&mut list, "studio's address", |m| m[0].ssh.as_ref() == Some(&at)).await;
    // Refused, saying why, nothing changed: here first, then by the daemon.
    for (bad, why) in [("-oProxyCommand=sh", "a dash"), ("alice@studio box", "spaces"), ("", "empty")] {
        let ssh = yori_client::SshAddress { address: bad.into(), port: None };
        let refused = within("a bad address", here.set_ssh("studio", Some(ssh))).await;
        assert!(matches!(&refused, Err(Error::NotAnswered(w)) if w.contains(why)), "{bad:?}: {refused:?}");
    }
    let refused = within("a machine not dialed", here.set_ssh("kai", None)).await;
    assert!(matches!(&refused, Err(Error::Refused(w)) if w.contains("no machine is called")), "{refused:?}");
    let now = within("the machines", here.machines()).await.unwrap();
    assert_eq!(now[0].ssh, Some(at), "nothing changed");
    // At the command line: heard without asking.
    laptop.yori(&["machines", "ssh", "studio", "ci-box"]);
    let ci = yori_client::SshAddress { address: "ci-box".into(), port: None };
    until_machines(&mut list, "the address set at the command line", |m| m[0].ssh.as_ref() == Some(&ci)).await;
    within("clearing it", here.set_ssh("studio", None)).await.unwrap();
    until_machines(&mut list, "no address", |m| m[0].ssh.is_none()).await;
}

/// A machine renamed through the client crate, by its
/// fingerprint (never its old name), is renamed in every client's machine
/// list; a name the daemon refuses comes back in its words, changing
/// nothing.
#[tokio::test]
async fn a_machine_is_renamed_by_its_fingerprint_and_a_refused_name_says_why_changing_nothing() {
    let (laptop, studio, build) = (Machine::new(), Machine::new(), Machine::new());
    let here = laptop.connect("alice").await;
    let mut list = here.machine_list();
    until_machines(&mut list, "the first reading: no machines", |m| m.is_empty()).await;
    let (nobody, nor_here) = (support::nobody_listening(), support::nobody_listening());
    laptop.yori(&["machines", "add", "studio", &nobody.local_addr().unwrap().to_string(), "--key", &key_of(&studio)]);
    laptop.yori(&["machines", "add", "build", &nor_here.local_addr().unwrap().to_string(), "--key", &key_of(&build)]);
    let now = until_machines(&mut list, "both", |m| m.len() == 2).await;
    let fingerprint = now.iter().find(|m| m.name == "studio").unwrap().fingerprint.to_string().replace(' ', "");
    within("renaming studio", here.name_machine(&fingerprint, "atelier")).await.unwrap();
    until_machines(&mut list, "studio renamed", |m| m.iter().any(|m| m.name == "atelier")).await;
    // Refused in the daemon's words: taken, blank, read as a key.
    for (bad, why) in [("build", "already called"), ("   ", "blank"), ("4f2c91d077aba91e", "fingerprint or a key")] {
        let refused = within("a refused name", here.name_machine(&fingerprint, bad)).await;
        assert!(matches!(&refused, Err(Error::Refused(w)) if w.contains(why)), "{bad:?}: {refused:?}");
    }
    let now = within("the machines", here.machines()).await.unwrap();
    let mut names: Vec<&str> = now.iter().map(|m| m.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["atelier", "build"], "nothing changed");
    let refused = within("a machine not dialed", here.name_machine("0123456789abcdef", "x")).await;
    assert!(matches!(&refused, Err(Error::Refused(_))), "{refused:?}");
}

/// Whether `studio`'s `yori net` lists a connection from `laptop`'s key.
fn connected_from(studio: &Machine, laptop: &Machine) -> bool {
    let key: serde_json::Value = serde_json::from_str(&laptop.yori(&["key", "--json"])).unwrap();
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    net["connections"].as_array().is_some_and(|c| c.iter().any(|c| c["fingerprint"] == key["fingerprint"]))
}

/// A client of another machine closed while a slow exec
/// there is still running (and another holder of it keeps it) ends its
/// connection at once: within 2 s that machine lists nothing from this
/// home, the exec is answered `Closed`, and nothing is asked there again.
#[tokio::test]
async fn a_client_closed_now_ends_its_connection_at_once_even_while_an_exec_is_under_way() {
    let (laptop, studio) = (Machine::new(), Machine::new());
    let (_here, _bob) = laptop_trusted_by(&laptop, &studio).await;
    let remote = std::sync::Arc::new(
        within("reaching studio", Client::connect_to_with(laptop.options("alice"), "studio")).await.unwrap(),
    );
    assert!(connected_from(&studio, &laptop), "connected to studio");
    // It leaves a file once studio has started it.
    let started = studio.home.join("exec-started");
    let slow = yori_client::Exec {
        argv: vec!["/bin/sh".into(), "-c".into(), "touch \"$0\"; exec sleep 20".into(), started.display().to_string()],
        cwd: None,
        env: vec![],
        stdin: None,
        timeout: Some(std::time::Duration::from_secs(30)),
    };
    let held = remote.clone();
    let running = tokio::spawn(async move { held.exec(slow).await });
    // Under way: studio has started it.
    eventually(support::WAIT, async || holds(started.exists())).await.expect("the exec never started");
    assert!(!running.is_finished());
    let closed = std::time::Instant::now();
    remote.close_now();
    let answered = within("the exec's answer", running).await.unwrap();
    assert!(matches!(answered, Err(Error::Closed)), "{answered:?}");
    // That machine lets go within 2 s (S-095 times it). Here the close is
    // told apart from the idle timeout that would end the connection
    // anyway (30 s of nothing): half of it, so each `yori net` asked on a
    // busy machine can't fail it.
    eventually(std::time::Duration::from_secs(15), async || holds(!connected_from(&studio, &laptop)))
        .await
        .unwrap_or_else(|()| panic!("studio still lists this home after {:?}", closed.elapsed()));
    eprintln!("studio let go {:?} after the close", closed.elapsed());
    let again = within("asking again", remote.has_git()).await;
    assert!(matches!(again, Err(Error::Closed)), "{again:?}");
}

/// Who `pane` was last told looks at its terminal, by name.
fn lookers(pane: &Pane) -> Option<Vec<String>> {
    pane.seen.iter().rev().find_map(|s| match s {
        Seen::Other(Event::Looking(l)) => Some(l.iter().map(|m| m.name.clone()).collect()),
        _ => None,
    })
}

#[tokio::test]
async fn who_looks_at_a_terminal_is_said_once_it_stays_and_heard_by_its_watchers_again_after_a_restart() {
    let m = Machine::new();
    let alice = m.connect("alice").await;
    let started = start(&alice, &["/bin/cat"]).await;
    let mut a = attach(&alice, &started.terminal).await;
    until_driver(&mut a, Some(true)).await;
    let bob = m.connect("bob").await;
    let b = attach(&bob, &started.terminal).await;
    a.until("bob watching", |e| matches!(e, Event::Watchers(w) if w.iter().any(|m| m.name == "bob"))).await;
    assert_eq!(lookers(&a).unwrap_or_default(), Vec::<String>::new(), "nobody has said they look yet");

    // Bob passes through it: on and off again within 150 ms says nothing.
    b.attachment.look(true).unwrap();
    b.attachment.look(false).unwrap();
    // Then stays: said once it has stayed, and Alice hears it.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let flickers = a.seen.iter().filter(|s| matches!(s, Seen::Other(Event::Looking(l)) if !l.is_empty())).count();
    b.attachment.look(true).unwrap();
    let asked = std::time::Instant::now();
    a.until("bob looking", |e| matches!(e, Event::Looking(l) if l.iter().any(|m| m.name == "bob"))).await;
    assert!(asked.elapsed() >= std::time::Duration::from_millis(140), "said after {:?}", asked.elapsed());
    assert_eq!(flickers, 0, "bob passing through was never said: {}", a.state());
    // Alice looks too: both, each connection on its own; Alice's is hers.
    a.attachment.look(true).unwrap();
    a.until("both looking", |e| matches!(e, Event::Looking(l) if l.len() == 2)).await;
    let mut both = lookers(&a).unwrap();
    both.sort();
    assert_eq!(both, ["alice", "bob"]);

    // The daemon restarts: it forgot who looked with the channels, and each
    // attachment says it again by itself.
    let said = m.restart();
    assert!(said.contains("restarted onto"), "{said}");
    a.until("reconnecting", |e| *e == Event::Reconnecting).await;
    a.until("both looking again", |e| matches!(e, Event::Looking(l) if l.len() == 2)).await;
    // Bob looks away: Alice hears it.
    b.attachment.look(false).unwrap();
    a.until("only alice looking", |e| matches!(e, Event::Looking(l) if l.len() == 1 && l[0].is_you)).await;
    drop(b);
}

/// Asks, over the network: Bob drives a
/// terminal at studio, and Kai, at the laptop, an editor of its session by
/// a key code. Kai asks: Bob's pane hears it and who asks; "Not now" ends
/// it, Kai told, and his next ask is refused saying when; asked again
/// later Kai cancels, Bob told; once more Bob hands over: Kai drives, told
/// he was handed it; and Bob, an owner, asks him with `ask_to_drive`
/// (`AskControl`), which asks and never takes, then cancels. (A daemon
/// without asks: the client's own tests, `v17::fake`.)
#[tokio::test]
async fn an_ask_ends_turned_down_cancelled_or_handed_and_both_sides_hear_how() {
    use yori_client::{AskEnd, InviteEvent, Role};
    let (laptop, studio) = (Machine::new(), Machine::new());
    // How long a "Not now" holds (10 s, short in tests).
    let not_now = yori_proto::timers::get().not_now_wait;
    let kai = laptop.connect("kai").await;
    let bob = studio.connect("bob").await;
    assert!(bob.can(Feature::Asks), "this build's daemon has asks");
    let started = start(&bob, &["/bin/cat"]).await;
    let mut driving = attach(&bob, &started.terminal).await;
    until_driver(&mut driving, Some(true)).await;
    let ten = std::time::Duration::from_secs(600);
    let mut invitation =
        within("inviting", bob.invite(&started.session, Role::Editor, ten, yori_client::JoinFrom::Networks))
            .await
            .unwrap();
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("studio listens").to_string();
    let joining = within("joining", kai.join(invitation.code(), &at, Some("kai"))).await.unwrap();
    let Some(InviteEvent::JoinRequest { join, .. }) = within("asked", invitation.next()).await else {
        panic!("bob wasn't asked")
    };
    invitation.confirm(join, true).unwrap();
    let joined = within("joined", joining.confirm(true)).await.unwrap();
    let remote =
        within("reaching studio", Client::connect_to_with(laptop.options("kai"), &joined.machine.name)).await.unwrap();
    let mut watching = attach(&remote, &started.terminal).await;
    until_driver(&mut watching, Some(false)).await;

    // Kai asks: the driver hears who, and both hear him asking.
    watching.attachment.take().unwrap();
    driving.until("kai asking", |e| matches!(e, Event::Asking(a) if a.iter().any(|m| m.name == "kai"))).await;
    driving.until("kai's ask", |e| matches!(e, Event::ControlRequested(m) if m.name == "kai")).await;
    watching.until("asking himself", |e| matches!(e, Event::Asking(a) if a.iter().any(|m| m.is_you))).await;
    let kai_id = driving
        .seen
        .iter()
        .find_map(|s| match s {
            Seen::Other(Event::ControlRequested(m)) => Some(m.id),
            _ => None,
        })
        .unwrap();

    // Not now: he is told, the driver too, and his next ask is refused.
    driving.attachment.not_now(kai_id).unwrap();
    // Who said it, as a value.
    watching
        .until("turned down", |e| matches!(e, Event::AskEnded(AskEnd::TurnedDown { by: Some(b) }) if b.name == "bob"))
        .await;
    driving
        .until(
            "its card goes",
            |e| matches!(e, Event::AskWithdrawn { by, how: AskEnd::TurnedDown { .. } } if by.id == kai_id),
        )
        .await;
    watching.attachment.ask_to_drive().unwrap();
    watching
        .until(
            "refused, saying when",
            // As a value from protocol 20.
            |e| matches!(e, Event::NotNow { by, seconds } if by.name == "bob" && (1..=not_now.as_secs()).contains(&u64::from(*seconds))),
        )
        .await;

    // Later: asked again and cancelled, the driver told.
    tokio::time::sleep(not_now + std::time::Duration::from_millis(200)).await;
    watching.attachment.ask_to_drive().unwrap();
    driving.until("asked again", |e| matches!(e, Event::Asking(a) if a.iter().any(|m| m.id == kai_id))).await;
    watching.attachment.cancel_ask().unwrap();
    watching.until("cancelled", |e| *e == Event::AskEnded(AskEnd::Cancelled)).await;
    driving
        .until("withdrawn", |e| matches!(e, Event::AskWithdrawn { by, how: AskEnd::Cancelled } if by.id == kai_id))
        .await;

    // Once more, and handed over: he drives, told how his ask ended.
    watching.attachment.take().unwrap();
    driving.until("asked once more", |e| matches!(e, Event::Asking(a) if a.iter().any(|m| m.id == kai_id))).await;
    driving.attachment.give(kai_id).unwrap();
    watching.until("handed", |e| *e == Event::AskEnded(AskEnd::Handed)).await;
    // He drives: said before how his ask ended.
    driver_is(&mut watching, Some(true)).await;
    watching.attachment.input("from kai\r").unwrap();
    driving.until_shows("from kai").await;

    // Bob, an owner, asks rather than takes: Kai is asked, and still drives.
    driving.attachment.ask_to_drive().unwrap();
    watching.until("bob's ask", |e| matches!(e, Event::ControlRequested(m) if m.name == "bob")).await;
    driving.until("asking himself", |e| matches!(e, Event::Asking(a) if a.iter().any(|m| m.is_you))).await;
    watching.attachment.input("kai still drives\r").unwrap();
    driving.until_shows("kai still drives").await;
    driver_is(&mut watching, Some(true)).await;
    driving.attachment.cancel_ask().unwrap();
    driving.until("cancelled", |e| *e == Event::AskEnded(AskEnd::Cancelled)).await;
    watching.until("bob's withdrawn", |e| matches!(e, Event::AskWithdrawn { how: AskEnd::Cancelled, .. })).await;
}

/// A session's history: an owner's client reads
/// it, oldest first, in pages, and is told each new entry as it is
/// recorded; a member's is refused as for a session they may not see, and
/// never told; the words both clients print are the client crate's.
#[tokio::test]
async fn an_owner_reads_a_sessions_history_and_hears_each_new_entry_and_a_member_is_refused() {
    use yori_client::{Happened, HistoryNews, history::words};
    let m = Machine::new();
    let alice = m.connect("alice").await;
    assert!(alice.can(Feature::SessionHistory));
    let mut news = alice.history_news();
    let started = start(&alice, &["/bin/cat"]).await;
    let page = within("the history", alice.session_history(&started.session, None, 500)).await.unwrap();
    assert!(!page.more);
    let lines: Vec<String> = page.entries.iter().map(|e| words::line(&e.what)).collect();
    assert_eq!(
        lines,
        [format!("alice started {}/1 (/bin/cat)", session_name(&alice).await), "alice joined as an owner".to_string()]
    );
    assert_eq!(page.entries.iter().map(|e| e.number).collect::<Vec<_>>(), [1, 2]);
    // Told as they were recorded, for this session.
    for want in &page.entries {
        let Some(HistoryNews::Entry { session, entry }) = within("news", news.next()).await else {
            panic!("no news of {want:?}")
        };
        assert_eq!((&session, &*entry), (&started.session, want));
    }
    // A page of the older ones only.
    let older = within("older", alice.session_history(&started.session, Some(2), 500)).await.unwrap();
    assert_eq!(older.entries, page.entries[..1]);

    // A member: refused as for a session they may not see, told nothing.
    let (_kais, kai) = member(&m, &alice, &started.session, "kai").await;
    let refused = within("kai's history", kai.session_history(&started.session, None, 500)).await;
    assert!(matches!(&refused, Err(Error::Refused(why)) if why.starts_with("no session called")), "{refused:?}");
    let mut kai_news = kai.history_news();
    let _watching = attach(&kai, &started.terminal).await;
    let joined = loop {
        match within("news of kai", news.next()).await {
            Some(HistoryNews::Entry { entry, .. }) if matches!(&entry.what, Happened::Joined { who, .. } if who.name == "kai") =>
            {
                break entry;
            }
            Some(_) => {}
            None => panic!("the client went"),
        }
    };
    assert_eq!(
        words::line(&joined.what),
        "kai joined with a key code, as an editor",
        "one line: his key code and his coming in"
    );
    assert!(kai_news.try_next().is_none(), "a member is never told");
}

/// The name of the one session `client` lists.
async fn session_name(client: &Client) -> String {
    let mut list = within("the sessions", client.sessions()).await.unwrap();
    until_listed(&mut list, "a session", |s| !s.is_empty()).await[0].name.clone()
}

#[tokio::test]
async fn an_invitation_dropped_closes_its_channel_so_invites_never_run_out() {
    use yori_client::Role;
    // Each invitation is waited on by a channel of its own, and a
    // connection may have at most 256 open: dropping one must close it,
    // even before it has heard its invite end (the history smoke check's
    // 6,000 key codes ran out at 256, 2026-11-12).
    let m = Machine::new();
    let alice = m.connect("alice").await;
    let started = start(&alice, &["/bin/cat"]).await;
    let ten = std::time::Duration::from_secs(600);
    for n in 0..300 {
        let invitation =
            within("inviting", alice.invite(&started.session, Role::Viewer, ten, yori_client::JoinFrom::Networks))
                .await
                .unwrap_or_else(|e| panic!("invite {n}: {e}"));
        let id = invitation.invite().id;
        drop(invitation);
        within("revoking", alice.revoke(&id)).await.unwrap();
    }
}

/// Whether a session is shared is its daemon's word,
/// kept current: solo while only the machine's owners are in it (its
/// machine keeps no tabs of it, and refuses an edit, saying so), shared
/// once someone joins it (its first tabs then from an owner's device; an
/// editor's edit waits for them), and solo again once they leave for good,
/// its tabs gone from its machine.
#[tokio::test]
async fn whether_a_session_is_shared_is_its_daemons_word_and_only_a_shared_one_keeps_tabs_there() {
    use yori_client::{Arrange, Node, PaneId, Tab, TabId};
    let m = Machine::new();
    let laptop = m.connect("alice").await;
    assert!(laptop.can(Feature::Shared));
    let first = start(&laptop, &["/bin/cat"]).await;
    let mut list = laptop.sessions().await.unwrap();
    let shared = |want: bool| {
        let id = first.session.clone();
        move |s: &[yori_client::Session]| s.iter().any(|x| x.id == id && x.shared == Some(want))
    };
    until_listed(&mut list, "the session to be solo", shared(false)).await;
    let one = |tab| {
        Arrange::Begin(vec![Tab {
            id: tab,
            root: Node::Pane { id: PaneId::fresh(), terminal: first.terminal.clone() },
        }])
    };
    match within("arranging a solo session", laptop.arrange(&first.session, one(TabId::fresh()))).await {
        Err(Error::Refused(why)) => assert!(why.ends_with("isn't shared: its tabs are each device's own"), "{why}"),
        other => panic!("expected a refusal, got {other:?}"),
    }

    // Kai joins: shared, with no tabs until this owner's device gives them.
    let (_kai_home, kai) = member(&m, &laptop, &first.session, "kai").await;
    until_listed(&mut list, "the session to be shared", shared(true)).await;
    let mut his = kai.sessions().await.unwrap();
    until_listed(&mut his, "kai to see it shared", shared(true)).await;
    let add =
        Arrange::AddTab { tab: TabId::fresh(), pane: PaneId::fresh(), terminal: first.terminal.clone(), before: None };
    match within("an editor's edit before any tabs", kai.arrange(&first.session, add)).await {
        Err(Error::Refused(why)) => assert!(why.ends_with("'s tabs come from its owner's device first"), "{why}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    let tab = TabId::fresh();
    within("giving it its first tabs", laptop.arrange(&first.session, one(tab))).await.unwrap();
    until_listed(&mut his, "kai to see its tabs", |s| s.iter().any(|x| x.structure.tabs.iter().any(|t| t.id == tab)))
        .await;

    // He leaves for good: solo again, and its machine keeps no tabs of it.
    within("leaving for good", kai.leave_for_good(&first.session)).await.unwrap();
    let id = first.session.clone();
    until_listed(&mut list, "the session to be solo again, with no tabs", move |s| {
        s.iter().any(|x| x.id == id && x.shared == Some(false) && x.structure.tabs.is_empty())
    })
    .await;
    within("ending", laptop.end(&first.terminal)).await.unwrap();
}
