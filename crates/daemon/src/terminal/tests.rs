//! The terminal's tests: control between people, asks, input and sizes,
//! redraws and histories, agents' typing, and its listing.

use super::people::Watcher;
use super::redraws::SCREEN_BUDGET;
use super::*;
use crate::link::Link;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;
use yori_proto::{Role, TITLE_EVERY};
use yori_vt::{Screen, clipboard};

/// The notice that input is taken again is the only one a client takes
/// for it: no other the daemon sends ends as it does. Every notice is
/// made from text in these files (or from a terminal's address, below).
#[test]
fn no_other_notice_reads_as_input_taken_again() {
    let sources = [
        include_str!("../lib.rs"),
        include_str!("../adopt.rs"),
        include_str!("../adopt_on_start.rs"),
        include_str!("../agent_seen.rs"),
        include_str!("../attach.rs"),
        include_str!("../bring_back.rs"),
        include_str!("../catch_up.rs"),
        include_str!("../config.rs"),
        include_str!("../conn.rs"),
        include_str!("../connection.rs"),
        include_str!("../credit.rs"),
        include_str!("../ended.rs"),
        include_str!("../ending.rs"),
        include_str!("../checked_end.rs"),
        include_str!("../forward.rs"),
        include_str!("../grant_checks.rs"),
        include_str!("../handover.rs"),
        include_str!("../key_changing.rs"),
        include_str!("../launch.rs"),
        include_str!("../reaching.rs"),
        include_str!("../records.rs"),
        include_str!("../request.rs"),
        include_str!("../request/ending.rs"),
        include_str!("../request/keeping.rs"),
        include_str!("../request/membership.rs"),
        include_str!("../request/removing.rs"),
        include_str!("../request/restarting.rs"),
        include_str!("../request/starting.rs"),
        include_str!("../serve.rs"),
        include_str!("../sessions_saved.rs"),
        include_str!("../start_terminal.rs"),
        include_str!("../startup.rs"),
        include_str!("../state_writes.rs"),
        include_str!("../status.rs"),
        include_str!("../task_guard.rs"),
        include_str!("../test_hooks.rs"),
        include_str!("../served.rs"),
        include_str!("../hang_up.rs"),
        include_str!("../channel_closing.rs"),
        include_str!("../terminal.rs"),
        include_str!("../terminal/agents.rs"),
        include_str!("../terminal/asks.rs"),
        include_str!("../terminal/control.rs"),
        include_str!("../terminal/create.rs"),
        include_str!("../terminal/ending.rs"),
        include_str!("../terminal/event.rs"),
        include_str!("../terminal/input.rs"),
        include_str!("../terminal/listing.rs"),
        include_str!("../terminal/people.rs"),
        include_str!("../terminal/program.rs"),
        include_str!("../terminal/properties.rs"),
        include_str!("../terminal/redraws.rs"),
        include_str!("../terminal/seen.rs"),
        include_str!("../terminal/watching.rs"),
        include_str!("../access.rs"),
        include_str!("../access/apply.rs"),
        include_str!("../access/machines.rs"),
        include_str!("../access/untrust.rs"),
        include_str!("../link.rs"),
        include_str!("../link/connect.rs"),
        include_str!("../link/dispatch.rs"),
        include_str!("../link/input.rs"),
        include_str!("../link/programs.rs"),
        include_str!("../transfer.rs"),
        include_str!("../transfer/exec.rs"),
        include_str!("../session.rs"),
        include_str!("../session/address.rs"),
        include_str!("../session/arrangement.rs"),
        include_str!("../session/begin.rs"),
        include_str!("../session/listed.rs"),
        include_str!("../session/members.rs"),
        include_str!("../events.rs"),
        include_str!("../events/changes.rs"),
        include_str!("../events/event_log.rs"),
        include_str!("../events/personal.rs"),
        include_str!("../events/subscribe.rs"),
        include_str!("../events/subscriber.rs"),
        include_str!("../files.rs"),
        include_str!("../files/put.rs"),
        include_str!("../files/write.rs"),
        include_str!("../grant.rs"),
        include_str!("../identity.rs"),
        include_str!("../invites.rs"),
        include_str!("../invites/expiry.rs"),
        include_str!("../invites/join.rs"),
        include_str!("../invites/limits.rs"),
        include_str!("../network.rs"),
        include_str!("../network/arrival.rs"),
        include_str!("../pairing.rs"),
        include_str!("../pairing/accept.rs"),
        include_str!("../pairing/dial.rs"),
        include_str!("../pairing/letter.rs"),
        include_str!("../pairing/nearby.rs"),
        include_str!("../pairing/window.rs"),
    ];
    for text in sources {
        assert!(!text.contains(yori_proto::INPUT_TAKEN_AGAIN), "a notice says it in its own words");
    }
    let link = Link::ended();
    let place = Place { session: 1, session_name: "pair".into(), id: 9, number: 1, name: None };
    let t = Terminal::new(
        place,
        crate::grant::RecordedStarter::Unnamed,
        "sh".into(),
        InHolder { link, id: 1 },
        FirstScreen::fresh(new_screen(80, 24).unwrap()),
    );
    for other in [
        unreachable_why(&t.address()),
        Told::InputStopped { address: t.address() }.to_string(),
        yori_proto::input_refused_once(&t.address()),
    ] {
        assert!(!other.ends_with(yori_proto::INPUT_TAKEN_AGAIN), "{other}");
    }
}

/// Each change of the program's own status is told, in
/// order, after the output that carried it, even several in one output;
/// a sub-task's record and a repeated report tell nothing.
#[test]
fn each_change_of_an_agents_own_status_is_told_in_order() {
    use yori_proto::AgentState::{Blocked, Done, Working};
    let place = Place { session: 1, session_name: "pair".into(), id: 9, number: 1, name: None };
    let t = Terminal::new(
        place,
        crate::grant::RecordedStarter::Unnamed,
        "sh".into(),
        InHolder { link: Link::ended(), id: 1 },
        FirstScreen::fresh(new_screen(80, 24).unwrap()),
    );
    let mut events = t.events.subscribe();
    let bytes = b"\x1b]7501;state=working\x1b\\\x1b]7501;state=done:id=sub\x1b\\\x1b]7501;state=done\x1b\\\x1b]7501;state=done\x1b\\\x1b]7501;state=working\x1b\\\x1b]7501;state=blocked\x1b\\";
    t.output(0, bytes);
    let mut told = Vec::new();
    while let Ok(event) = events.try_recv() {
        match event {
            Event::Output(_) => told.push(None),
            Event::Agent(s) => told.push(Some((s.state, s.turn, s.live))),
            _ => {}
        }
    }
    assert_eq!(
        told,
        [
            None,
            Some((Some(Working), 0, true)),
            Some((Some(Done), 1, true)),
            Some((Some(Working), 1, true)),
            Some((Some(Blocked), 2, true)),
        ]
    );
    assert_eq!(Terminal::agent_status(&t.state.lock().unwrap()).map(|s| s.live), Some(false));
}

/// A program flipping its state in a loop changes its
/// listing at most once per [`TITLE_EVERY`], and the latest always
/// goes; nothing waits once it is quiet.
#[tokio::test]
async fn a_program_flipping_its_state_in_a_loop_changes_the_listing_ten_times_a_second_at_most() {
    use crate::events::{Events, Next, Shape};
    let place = Place { session: 1, session_name: "pair".into(), id: 9, number: 1, name: None };
    let t = Terminal::new(
        place,
        crate::grant::RecordedStarter::Unnamed,
        "sh".into(),
        InHolder { link: Link::ended(), id: 1 },
        FirstScreen::fresh(new_screen(80, 24).unwrap()),
    );
    let e = Events::new();
    t.publish_to(e.clone(), None);
    e.session(Shape {
        id: 1,
        name: "pair".into(),
        created: 0,
        members: vec![],
        persons: BTreeMap::new(),
        terminals: vec![9],
        structure: Default::default(),
        shared: false,
    });
    let (wake, _) = e.subscribe(1, crate::grant::Grant::Machine, None, None);
    let listed = |next: Next| match next {
        Next::Events(batch) => batch
            .into_iter()
            .filter_map(|(_, c)| match c {
                yori_proto::Change::Terminal { terminal, .. } => Some(terminal.agent),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let flip = b"\x1b]7501;state=working\x1b\\\x1b]7501;state=done\x1b\\";
    let started = std::time::Instant::now();
    let mut at = 0;
    for _ in 0..500 {
        t.output(at, flip);
        at += flip.len() as u64;
    }
    let tenths = started.elapsed().as_millis() / TITLE_EVERY.as_millis();
    let mut told = Vec::new();
    loop {
        let got = listed(e.next(1, &wake));
        if got.is_empty() {
            break;
        }
        told.extend(got);
    }
    assert!(told.len() as u128 <= tenths + 2, "{} listing changes in {tenths} tenths", told.len());
    // The latest goes once its tenth is up, and nothing after it.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while told.last().cloned().flatten().map(|a| (a.state, a.turn)) != Some((yori_proto::AgentState::Done, 500)) {
        let got = listed(e.next(1, &wake));
        if got.is_empty() {
            tokio::time::timeout_at(deadline, wake.notified()).await.expect("the latest was never listed");
        }
        told.extend(got);
    }
    assert!(!t.state.lock().unwrap().title_due, "nothing waits once the latest is listed");
}

/// A client attached hears a turn end at once, before the
/// listing says it (at most `TITLE_EVERY` later). What its person saw
/// then is kept, never past the turns counted, and told once the
/// listing says the turn: never lost, and never told before the turn.
#[tokio::test]
async fn a_turn_seen_before_the_listing_says_it_is_kept_and_told_once_it_does() {
    use crate::events::{Events, Next, Shape};
    let place = Place { session: 1, session_name: "pair".into(), id: 9, number: 1, name: None };
    let t = Terminal::new(
        place,
        crate::grant::RecordedStarter::Unnamed,
        "sh".into(),
        InHolder { link: Link::ended(), id: 1 },
        FirstScreen::fresh(new_screen(80, 24).unwrap()),
    );
    let e = Events::new();
    t.publish_to(e.clone(), None);
    e.session(Shape {
        id: 1,
        name: "pair".into(),
        created: 0,
        members: vec![],
        persons: BTreeMap::new(),
        terminals: vec![9],
        structure: Default::default(),
        shared: false,
    });
    let (wake, _) = e.subscribe(1, crate::grant::Grant::Machine, None, None);
    let who = Who { name: "alice".into(), fingerprint: None, role: Role::Owner, person: Person::Owner };
    let watcher = Watcher { who, person: Person::Owner, keyed: None, cols: 80, rows: 24 };
    t.state.lock().unwrap().watchers.insert(2, watcher);
    let listed = |next: Next| -> Vec<(u64, u64)> {
        match next {
            Next::Events(batch) => batch
                .into_iter()
                .filter_map(|(_, c)| match c {
                    yori_proto::Change::Terminal { terminal, .. } => terminal.agent.map(|a| (a.turn, a.seen)),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    };
    let report = |at: u64, state: &str| {
        let bytes = format!("\x1b]7501;state={state}\x1b\\");
        t.output(at, bytes.as_bytes());
        at + bytes.len() as u64
    };
    let at = report(0, "working");
    // The listing changed a moment ago, as its throttle has it, so the
    // turn that ends now waits to be listed (nothing here yields to
    // let it, until the end).
    t.state.lock().unwrap().titled_at = Some(Instant::now() + std::time::Duration::from_secs(1));
    report(at, "done");
    assert_eq!(t.state.lock().unwrap().agent.status(false).turn, 1, "the turn is counted");
    assert_eq!(t.listed_agent().map(|a| a.turn), Some(0), "and not yet listed");
    // Her client says she saw it (and further, which is never kept).
    assert!(t.seen(2, 5), "kept, as far as the turns counted");
    assert_eq!(t.seen_now(), (1, BTreeMap::from([(Person::Owner, 1)])), "what its record keeps");
    assert!(!t.seen(2, 1), "the same again changes nothing");
    // Told nothing of it yet: the listing doesn't say the turn.
    let mut told = Vec::new();
    loop {
        let got = listed(e.next(1, &wake));
        if got.is_empty() {
            break;
        }
        told.extend(got);
    }
    assert!(told.iter().all(|(turn, seen)| seen <= turn), "never told seen past the listed turn: {told:?}");
    assert!(!told.contains(&(1, 1)), "{told:?}");
    // Once the listing says the turn, she is told she has seen it.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while !told.contains(&(1, 1)) {
        let got = listed(e.next(1, &wake));
        if got.is_empty() {
            tokio::time::timeout_at(deadline, wake.notified()).await.expect("never told she saw it");
        }
        told.extend(got);
    }
    assert_eq!(told.last(), Some(&(1, 1)), "{told:?}");
}

/// The folder listed (and kept, for
/// a kept terminal) is the one the program reported (OSC 7), else the
/// one its holder read, else the one it was started in.
#[test]
fn the_folder_is_the_reported_one_else_the_one_read_else_where_it_started() {
    let place = Place { session: 1, session_name: "pair".into(), id: 9, number: 1, name: None };
    let t = Terminal::new(
        place,
        crate::grant::RecordedStarter::Unnamed,
        "sh".into(),
        InHolder { link: Link::ended(), id: 1 },
        FirstScreen::fresh(new_screen(80, 24).unwrap()),
    );
    let listed = || t.entry().folder;
    t.started_in(Some("/work/api".into()));
    assert_eq!(listed().as_deref(), Some("/work/api"));
    // Its foreground process is read in a folder, then after a `cd`.
    t.set_folder_read(Some("/home/me/src/api".into()));
    assert_eq!(listed().as_deref(), Some("/home/me/src/api"));
    t.set_folder_read(Some("/home/me/src/api/lib".into()));
    assert_eq!(listed().as_deref(), Some("/home/me/src/api/lib"));
    // None can be read: where it started.
    t.set_folder_read(None);
    assert_eq!(listed().as_deref(), Some("/work/api"));
    // The program reports one: it wins, whatever is read after.
    t.output(0, b"\x1b]7;file://host/srv/reported\x07");
    assert_eq!(listed().as_deref(), Some("/srv/reported"));
    t.set_folder_read(Some("/home/me/src/api/docs".into()));
    assert_eq!(listed().as_deref(), Some("/srv/reported"));
}

fn state() -> State {
    State {
        screen: Screen::new(80, 24).unwrap(),
        applied: 0,
        approximate: None,
        unreachable: false,
        watchers: BTreeMap::new(),
        driver: None,
        roster: BTreeMap::new(),
        resizes: 0,
        size_owed: false,
        redraw: None,
        redraws_built: 0,
        histories: Vec::new(),
        histories_built: Arc::default(),
        clipboard: clipboard::Reads::default(),
        ended: None,
        log: None,
        history: None,
        title: None,
        folder: None,
        folder_read: None,
        started_in: None,
        titled_at: None,
        title_due: false,
        title_timer: None,
        ended_at: None,
        cap_hit: false,
        program: None,
        keep: false,
        agent: Default::default(),
        listed_agent: None,
        program_pid: None,
        token_hash: None,
        answers_from: 0,
        exiting: false,
        end_sent: None,
        exit_order: None,
        asks: Vec::new(),
        not_now: Vec::new(),
        ask_timer: None,
        looking: Default::default(),
        drove_before: None,
        nowhere: Default::default(),
        seen: BTreeMap::new(),
        parent: None,
        outlive: false,
        conversation: None,
        ports: Vec::new(),
        ports_watch: None,
        input_mode: yori_proto::InputMode::Raw,
        mic_ready: false,
        control_generation: 0,
        mic_holder: None,
        mic_recording: false,
    }
}

/// Each key name, encoded by the screen in its modes now.
#[test]
fn an_agents_keys_are_encoded_in_the_programs_modes() {
    use yori_proto::{KeyPress, NamedKey};
    let k = |key, ctrl, alt, shift| KeyPress { key, ctrl, alt, shift };
    let keys = |screen: &Screen, list: Vec<KeyPress>| AgentTyping::Keys(list).encode(screen).unwrap();
    let normal = Screen::new(80, 24).unwrap();
    let mut app = Screen::new(80, 24).unwrap();
    app.feed(b"\x1b[?1h\x1b[?2004h");
    let one = |key| k(key, false, false, false);
    for (key, plain, application) in [
        (NamedKey::Up, &b"\x1b[A"[..], &b"\x1bOA"[..]),
        (NamedKey::Left, b"\x1b[D", b"\x1bOD"),
        (NamedKey::Home, b"\x1b[H", b"\x1bOH"),
        (NamedKey::Enter, b"\r", b"\r"),
        (NamedKey::Escape, b"\x1b", b"\x1b"),
        (NamedKey::Tab, b"\t", b"\t"),
        (NamedKey::Backspace, b"\x7f", b"\x7f"),
        (NamedKey::PageUp, b"\x1b[5~", b"\x1b[5~"),
        (NamedKey::F(5), b"\x1b[15~", b"\x1b[15~"),
        (NamedKey::Space, b" ", b" "),
        (NamedKey::Char('a'), b"a", b"a"),
    ] {
        assert_eq!(keys(&normal, vec![one(key)]), plain, "{key:?}");
        assert_eq!(keys(&app, vec![one(key)]), application, "{key:?} in application cursor mode");
    }
    assert_eq!(keys(&normal, vec![k(NamedKey::Char('c'), true, false, false)]), b"\x03", "ctrl-c");
    assert_eq!(keys(&normal, vec![k(NamedKey::Char('x'), false, true, false)]), b"\x1bx", "alt-x");
    assert_eq!(keys(&normal, vec![k(NamedKey::Tab, false, false, true)]), b"\x1b[Z", "shift-tab");
    assert_eq!(keys(&normal, vec![k(NamedKey::Char('a'), false, false, true)]), b"A", "shift-a");
    // Text pasted bracketed only when the program asked, then Enter.
    let text = |s: &Screen| AgentTyping::Text { text: "go".into(), enter: true }.encode(s).unwrap();
    assert_eq!(text(&normal), b"go\r");
    assert_eq!(text(&app), b"\x1b[200~go\x1b[201~\r");
    let no_enter = AgentTyping::Text { text: "go".into(), enter: false }.encode(&normal).unwrap();
    assert_eq!(no_enter, b"go");
}

#[test]
fn a_redraw_is_built_once_per_screen_state_and_never_served_for_another() {
    let mut s = state();
    let first = s.redraw().unwrap();
    assert_eq!(first.as_ptr(), s.redraw().unwrap().as_ptr(), "the same state built twice");
    assert_eq!(s.redraws_built, 1);

    // The session drops the redraw on every change; even if it didn't,
    // the key would no longer match. Output:
    s.screen.feed(b"hello");
    s.applied += 5;
    let fed = s.redraw().unwrap();
    assert_ne!(first.as_ptr(), fed.as_ptr());
    assert_eq!(&*fed, &s.screen.redraw_within(SCREEN_BUDGET).unwrap()[..]);
    // A resize, and one back: the same output and size, but reflow may
    // not undo itself, so it is another state.
    for (cols, rows) in [(100, 30), (80, 24)] {
        s.screen.resize(cols, rows).unwrap();
        s.resizes += 1;
        s.redraw().unwrap();
    }
    assert_eq!(s.redraws_built, 4);
    assert_eq!(s.redraw().unwrap().as_ptr(), s.redraw().unwrap().as_ptr());
    assert_eq!(s.redraws_built, 4);
}

#[tokio::test]
async fn a_history_is_written_out_off_the_lock_once_per_state_and_size() {
    let built = |s: &State| s.histories_built.load(std::sync::atomic::Ordering::SeqCst);
    let mut s = state();
    for i in 0..300 {
        s.screen.feed(format!("line-{i}\r\n").as_bytes());
    }
    s.applied = 1;
    // Under the lock, only a snapshot is taken: nothing is written out
    // until someone waits for it, elsewhere.
    let asked = s.history(7);
    assert_eq!(built(&s), 0);
    let bytes = asked.bytes().await;
    assert_eq!(built(&s), 1);
    let mut fed = Screen::new(80, 24).unwrap();
    fed.feed(&bytes);
    fed.end_history();
    assert_eq!(fed.scrollback().len(), 100, "rounded up to 100");
    // As many lines once rounded, at this state: the same one.
    for lines in [1, 50, 100] {
        assert_eq!(s.history(lines).bytes().await.as_ptr(), bytes.as_ptr());
    }
    assert_eq!(built(&s), 1);
    s.history(101).bytes().await;
    s.history(u32::MAX as usize).bytes().await;
    s.history(1_000).bytes().await;
    assert_eq!(built(&s), 3);
    assert!(s.history(0).bytes().await.is_empty());
    assert_eq!(built(&s), 3, "none asked for is none built");
    // Another state: built again.
    s.screen.feed(b"more\r\n");
    s.applied += 1;
    s.history(100).bytes().await;
    assert_eq!(built(&s), 4);
}

fn alice_ended() -> EndedBy {
    let shown = yori_proto::Person { name: "alice".into(), fingerprint: None, you: true, this_device: false };
    EndedBy { ender: crate::grant::Ender { device: crate::grant::Starter::ThisMachine, name: "alice".into() }, shown }
}

/// An end sent on one link, its holder reached again on another while the
/// program still runs: the end may never have reached it, so nobody is
/// noted as ending it; reached on the same link, or once it has exited,
/// the ender stays.
#[test]
fn an_ender_is_forgotten_only_when_its_holder_is_reached_on_another_link_while_running() {
    let (sent_on, other) = (Link::ended(), Link::ended());
    let sent = || Some(ending::EndSent::new(alice_ended(), &sent_on));
    let mut running = State { end_sent: sent(), ..state() };
    ending::reached_on(&mut running, &sent_on);
    assert!(running.end_sent.is_some(), "the same link");
    ending::reached_on(&mut running, &other);
    assert!(running.end_sent.is_none(), "another link, running");
    let mut exited = State { end_sent: sent(), ended: Some(Ending::Exited(Some(0))), ..state() };
    ending::reached_on(&mut exited, &other);
    assert!(exited.end_sent.is_some(), "another link, exited");
}

/// An end its program can't be told is refused before anything is noted
/// for it: unreachable, or ended.
#[test]
fn an_end_that_cant_be_told_is_refused_before_its_ender_is_noted() {
    let place = Place { session: 1, session_name: "pair".into(), id: 9, number: 1, name: None };
    let t = Terminal::new(
        place,
        crate::grant::RecordedStarter::Unnamed,
        "sh".into(),
        InHolder { link: Link::ended(), id: 1 },
        FirstScreen { screen: new_screen(80, 24).unwrap(), applied: 0, approximate: None },
    );
    let noted = std::cell::Cell::new(false);
    let refused = t.end(Some(&alice_ended()), |_| noted.set(true));
    assert!(matches!(refused, Err(CannotEnd::Unreachable(_))), "{refused:?}");
    t.state.lock().unwrap().exiting = true;
    let refused = t.end(Some(&alice_ended()), |_| noted.set(true));
    assert!(matches!(refused, Err(CannotEnd::Ended(_))), "{refused:?}");
    assert!(!noted.get() && t.ended_by().is_none());
}

/// Who ended a program is what its helpers are ended as only once it has
/// exited: nobody while it runs, and nobody once it was lost.
#[test]
fn an_exit_names_who_ended_it_and_a_loss_names_nobody() {
    let ended_as = |ending: Option<fn(&Terminal)>| {
        let place = Place { session: 1, session_name: "pair".into(), id: 9, number: 1, name: None };
        let link = Link::ended();
        let t = Terminal::new(
            place,
            crate::grant::RecordedStarter::Unnamed,
            "sh".into(),
            InHolder { link: link.clone(), id: 1 },
            FirstScreen { screen: new_screen(80, 24).unwrap(), applied: 0, approximate: None },
        );
        t.state.lock().unwrap().end_sent = Some(ending::EndSent::new(alice_ended(), &link));
        if let Some(end) = ending {
            end(&t);
        }
        t.exit_ended_by().map(|b| b.ender.name)
    };
    assert_eq!(ended_as(None), None, "still running");
    assert_eq!(ended_as(Some(|t| t.exited(Some(129)))), Some("alice".to_string()), "exited");
    assert_eq!(ended_as(Some(|t| t.lost())), None, "lost");
}
