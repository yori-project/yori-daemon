use super::mapper::{After, Attaching, Mapper};
use super::pending::MAX_ERRORS;
use super::*;
use crate::{AskEnd, ControlHow, Member, Person, Role};
use yori_proto::Present;
use yori_proto::{Presence, ServerMsg};

/// Attached as `pair/1`, at 80×24, on connection `me`.
fn attaching((me, tells): (u64, bool), screen: Bytes, history: bool) -> Attaching<'static> {
    Attaching { me, tells, terminal: "pair/1", cols: 80, rows: 24, screen, history }
}

#[test]
fn from_22_an_attachment_comes_back_by_the_id_attached_named_never_by_what_the_list_says() {
    let listed = || Some("#00000000000000aa".to_string());
    // A daemon of 22: the id it named, by address or by id, the list
    // never asked (it may lag: the old terminal at the address still
    // listed, the new one not yet).
    let never = || -> Option<String> { panic!("the list was asked") };
    assert_eq!(again_as("pair/build", Some(0xbb), never), "#00000000000000bb");
    assert_eq!(again_as("#00000000000000cc", Some(0xbb), never), "#00000000000000bb");
    // An older daemon: by its id when attached by it; by address, the
    // running terminal the list gives there, else the address.
    assert_eq!(again_as("#00000000000000cc", None, never), "#00000000000000cc");
    assert_eq!(again_as("pair/build", None, listed), "#00000000000000aa");
    assert_eq!(again_as("pair/build", None, || None), "pair/build");
}

fn present(id: u64, name: &str, role: yori_proto::Role, watching: bool, driving: bool) -> Present {
    Present {
        id,
        name: name.into(),
        fingerprint: None,
        role,
        watching,
        driving,
        looking: false,
        asking: false,
        you: false,
        ask_order: None,
    }
}

fn presence(driver: Option<u64>, cols: u16, rows: u16) -> ServerMsg {
    let members = vec![
        present(1, "me", yori_proto::Role::Owner, true, driver == Some(1)),
        present(2, "kai", yori_proto::Role::Editor, true, driver == Some(2)),
    ];
    ServerMsg::Presence(Presence { members, driver, cols, rows })
}

fn me() -> Member {
    Member { id: MemberId(1), name: "me".into(), fingerprint: None, role: Role::Owner, is_you: true }
}

fn kai() -> Member {
    Member { id: MemberId(2), name: "kai".into(), fingerprint: None, role: Role::Editor, is_you: false }
}

/// From protocol 20: the daemon says who is you and
/// the order of asks, and tells how control moved, keys going nowhere
/// and "Not now" as values, which come out as the crate's own.
#[test]
fn from_protocol_20_you_the_order_of_asks_and_control_news_are_the_daemons() {
    let mut m = Mapper::default();
    m.attached(attaching((5, true), Bytes::new(), false));
    // Window 5 is this client; 6 is another window of its person (the
    // daemon says so); 2 and 3 ask, 3 first.
    let member = |id, name: &str, you, ask_order| Present {
        you,
        ask_order,
        asking: ask_order.is_some(),
        ..present(id, name, yori_proto::Role::Editor, true, false)
    };
    let p = Presence {
        members: vec![
            member(2, "kai", false, Some(1)),
            member(3, "mia", false, Some(0)),
            member(5, "me", true, None),
            member(6, "me", true, None),
        ],
        driver: Some(6),
        cols: 80,
        rows: 24,
    };
    let (events, _) = m.message(ServerMsg::Presence(p));
    let asking = events.iter().find_map(|e| match e {
        Event::Asking(a) => Some(a.iter().map(|m| m.name.clone()).collect::<Vec<_>>()),
        _ => None,
    });
    assert_eq!(asking.as_deref(), Some(&["mia".to_string(), "kai".to_string()][..]), "in the daemon's order");
    let driver = events.iter().find_map(|e| match e {
        Event::Driver(d) => d.clone(),
        _ => None,
    });
    assert!(driver.is_some_and(|d| d.is_you), "another window of this person drives: you, as the daemon said");
    // How control moved, worded by the app: the crate's value.
    let you = yori_proto::Person { name: "me".into(), fingerprint: None, you: true };
    let kai = yori_proto::Person { name: "kai".into(), fingerprint: None, you: false };
    let moved = yori_proto::ControlMove {
        from: Some(kai.clone()),
        to: Some(you.clone()),
        how: yori_proto::ControlHow::Handed { by: kai.clone() },
    };
    let (events, _) = m.message(ServerMsg::ControlMoved(moved));
    let Some(Event::ControlMoved(c)) = events.first() else { panic!("{events:?}") };
    assert!(matches!(&c.how, ControlHow::Handed { by } if by.name == "kai" && !by.is_you));
    assert!(c.to.as_ref().is_some_and(|p| p.is_you));
    let notice = ServerMsg::Notice(yori_proto::Notice::KeysGoNowhere { driver: Some(kai.clone()) });
    assert!(matches!(&m.message(notice).0[..], [Event::KeysGoNowhere { driver: Some(d) }] if d.name == "kai"));
    let refused = ServerMsg::Refused { id: 4, refusal: yori_proto::Refusal::NotNow { by: kai, seconds: 7 } };
    assert!(matches!(&m.message(refused).0[..], [Event::NotNow { by, seconds: 7 }] if by.name == "kai"));
    // Input refused or taken again: in the words they always had.
    let again = m.message(ServerMsg::Notice(yori_proto::Notice::InputTakenAgain)).0;
    assert_eq!(again, [Event::InputTakenAgain(yori_proto::input_taken_again("pair/1"))]);
    let stopped = m.message(ServerMsg::Notice(yori_proto::Notice::InputStopped)).0;
    assert_eq!(stopped, [Event::Error(yori_proto::input_stopped("pair/1"))]);
}

/// Drop the watchers and who looks, which most tests don't look at.
fn but_watchers(events: Vec<Event>) -> Vec<Event> {
    let drop = |e: &Event| matches!(e, Event::Watchers(_) | Event::Looking(_) | Event::Asking(_) | Event::Lead(_));
    events.into_iter().filter(|e| !drop(e)).collect()
}

#[test]
fn every_window_of_this_machines_owners_is_you_to_an_owner_and_only_its_own_to_a_member() {
    // The owner's Mac app (1) and a `yori attach` on the machine's own
    // socket ("desktop", 2), both Owners; Kai (3), an editor.
    let members = |driver: Option<u64>| {
        vec![
            present(1, "me", yori_proto::Role::Owner, true, driver == Some(1) || driver == Some(2)),
            present(2, "desktop", yori_proto::Role::Owner, true, driver == Some(1) || driver == Some(2)),
            present(3, "kai", yori_proto::Role::Editor, true, driver == Some(3)),
        ]
    };
    let mut m = Mapper::default();
    m.attached(attaching((1, false), Bytes::new(), false));
    let (events, _) =
        m.message(ServerMsg::Presence(Presence { members: members(Some(2)), driver: Some(2), cols: 80, rows: 24 }));
    let watchers = events.iter().find_map(|e| if let Event::Watchers(w) = e { Some(w.clone()) } else { None }).unwrap();
    assert_eq!(
        watchers.iter().map(|w| (w.name.as_str(), w.is_you)).collect::<Vec<_>>(),
        [("me", true), ("desktop", true), ("kai", false)]
    );
    assert!(events.contains(&Event::Driver(Some(me()))), "{events:?}");
    // To Kai's connection, the owners are someone else.
    let mut k = Mapper::default();
    k.attached(attaching((3, false), Bytes::new(), false));
    let (events, _) =
        k.message(ServerMsg::Presence(Presence { members: members(Some(2)), driver: Some(2), cols: 80, rows: 24 }));
    let watchers = events.iter().find_map(|e| if let Event::Watchers(w) = e { Some(w.clone()) } else { None }).unwrap();
    assert_eq!(
        watchers.iter().map(|w| (w.name.as_str(), w.is_you)).collect::<Vec<_>>(),
        [("me", false), ("desktop", false), ("kai", true)]
    );
}

#[test]
fn attaching_tells_the_size_before_the_redraw() {
    let mut m = Mapper::default();
    let events = m.attached(attaching((1, false), Bytes::from_static(b"screen"), false));
    assert_eq!(events, [Event::Size { cols: 80, rows: 24 }, Event::Redraw(Bytes::from_static(b"screen"))]);
}

#[test]
fn history_comes_between_the_size_and_the_redraw() {
    let mut m = Mapper::default();
    let events = m.attached(attaching((1, false), Bytes::from_static(b"screen"), true));
    assert_eq!(events, [Event::Size { cols: 80, rows: 24 }], "the redraw waits for the history");
    let piece = |b: &'static [u8], last| ServerMsg::History { bytes: Bytes::from_static(b), last };
    assert_eq!(m.message(piece(b"one\r\n", false)).0, [Event::History(Bytes::from_static(b"one\r\n"))]);
    assert_eq!(
        m.message(piece(b"two", true)).0,
        [Event::History(Bytes::from_static(b"two")), Event::Redraw(Bytes::from_static(b"screen"))]
    );
    assert_eq!(
        m.message(ServerMsg::Output(Bytes::from_static(b"live"))).0,
        [Event::Output(Bytes::from_static(b"live"))]
    );
    // With none to tell, an empty last piece, then the redraw.
    m.attached(attaching((1, false), Bytes::from_static(b"again"), true));
    assert_eq!(
        m.message(piece(b"", true)).0,
        [Event::History(Bytes::new()), Event::Redraw(Bytes::from_static(b"again"))]
    );
}

#[test]
fn a_presence_tells_only_what_changed_driver_and_watchers_before_the_size() {
    let mut m = Mapper::default();
    m.attached(attaching((1, false), Bytes::new(), false));
    let (events, after) = m.message(presence(Some(1), 80, 24));
    assert_eq!(
        events,
        [
            Event::Driver(Some(me())),
            Event::Lead(true),
            Event::Watchers(vec![me(), kai()]),
            Event::Looking(vec![]),
            Event::Asking(vec![])
        ]
    );
    assert_eq!(after, After::Carry);
    assert_eq!(m.message(presence(Some(1), 80, 24)).0, [], "nothing changed");
    assert_eq!(
        but_watchers(m.message(presence(Some(2), 120, 40)).0),
        [Event::Driver(Some(kai())), Event::Size { cols: 120, rows: 40 }]
    );
    assert_eq!(but_watchers(m.message(presence(None, 120, 40)).0), [Event::Driver(None)]);
}

#[test]
fn who_looks_is_told_when_it_changes_watchers_only_after_who_watches() {
    let mut m = Mapper::default();
    m.attached(attaching((1, false), Bytes::new(), false));
    let looks = |kai_looks: bool, kai_watches: bool| {
        let members = vec![
            Present { looking: false, ..present(1, "me", yori_proto::Role::Owner, true, true) },
            Present { looking: kai_looks, ..present(2, "kai", yori_proto::Role::Editor, kai_watches, false) },
        ];
        ServerMsg::Presence(Presence { members, driver: Some(1), cols: 80, rows: 24 })
    };
    let (events, _) = m.message(looks(true, true));
    assert_eq!(
        events,
        [
            Event::Driver(Some(me())),
            Event::Lead(true),
            Event::Watchers(vec![me(), kai()]),
            Event::Looking(vec![kai()]),
            Event::Asking(vec![])
        ]
    );
    assert_eq!(m.message(looks(true, true)).0, [], "nothing changed");
    assert_eq!(m.message(looks(false, true)).0, [Event::Looking(vec![])]);
    // Someone who doesn't watch it never looks at it, whatever is said.
    assert_eq!(m.message(looks(true, false)).0, [Event::Watchers(vec![me()])]);
    // Unread, only the latest of who looks waits for the app.
    let mut p = Pending::default();
    p.push(Event::Looking(vec![kai()]));
    p.push(Event::Looking(vec![]));
    assert_eq!(std::iter::from_fn(|| p.pop()).collect::<Vec<_>>(), [Event::Looking(vec![])]);
}

#[test]
fn unreachable_is_told_once_and_the_next_presence_says_reachable() {
    let mut m = Mapper::default();
    m.attached(attaching((1, false), Bytes::new(), false));
    m.message(presence(Some(1), 80, 24));
    let why = "t is unreachable: its holder isn't answering. The program may still be running; \
                   the daemon keeps trying to reach it";
    let notice = |message: String| ServerMsg::Error { id: None, message };
    assert_eq!(m.message(notice(why.into())), (vec![Event::Unreachable], After::Carry));
    assert_eq!(m.message(notice(format!("{why}; your input wasn't delivered"))).0, [], "told once");
    assert_eq!(m.message(presence(Some(1), 80, 24)).0, [Event::Reachable]);
    // News that keys are taken again is no refusal.
    let refused = "pair/1 isn't taking more input for now: this input wasn't delivered";
    m.message(ServerMsg::Error { id: None, message: refused.into() });
    let again = yori_proto::input_taken_again("pair/1");
    let notice = ServerMsg::Error { id: None, message: again.clone() };
    assert_eq!(m.message(notice), (vec![Event::InputTakenAgain(again)], After::Carry));
    assert_eq!(m.notice, None, "the refusal it ends isn't why a later Closed came");
    // Only the whole notice for this terminal: another's, or the same
    // words at the end of something else, is a notice like any other.
    let once = yori_proto::input_refused_once("pair/1");
    let notice = ServerMsg::Error { id: None, message: once.clone() };
    assert_eq!(m.message(notice), (vec![Event::InputRefused(once)], After::Carry));
    assert_eq!(m.notice, None, "nor is a refusal of one input");
    let other = yori_proto::input_taken_again("pair/2");
    let notice = ServerMsg::Error { id: None, message: other.clone() };
    assert_eq!(m.message(notice), (vec![Event::Error(other)], After::Carry));
}

#[test]
fn a_channel_closed_unasked_after_a_notice_keeps_the_notice_as_why() {
    let mut m = Mapper::default();
    m.attached(attaching((1, false), Bytes::new(), false));
    let why = "your access to pair was removed";
    let notice = ServerMsg::Error { id: None, message: why.into() };
    assert_eq!(m.message(notice), (vec![Event::Error(why.into())], After::Carry));
    assert_eq!(m.message(ServerMsg::Closed), (vec![], After::Closed));
    assert_eq!(m.notice.take().as_deref(), Some(why), "the attachment's `Detached` says it");
    // A request refused with its id is no reason for a close.
    let refused = ServerMsg::Error { id: Some(4), message: "no".into() };
    m.message(refused);
    assert_eq!(m.notice, None);
    // Nor is a notice that something else came after.
    m.message(ServerMsg::Error { id: None, message: "the screen is too big to send".into() });
    m.message(ServerMsg::Output(Bytes::from_static(b"x")));
    assert_eq!(m.notice, None, "only for the `Closed` right after it");
}

#[test]
fn a_refused_request_on_the_channel_reaches_the_app_in_the_daemons_words() {
    let mut m = Mapper::default();
    let said = "a terminal needs at least one column and one row";
    let refused = ServerMsg::Error { id: Some(4), message: said.into() };
    assert_eq!(m.message(refused), (vec![Event::Error(said.into())], After::Carry));
    assert_eq!(m.message(ServerMsg::Done { id: 5 }), (vec![], After::Carry));
}

#[test]
fn someone_asking_to_drive_is_named_from_the_presence() {
    let mut m = Mapper::default();
    m.attached(attaching((1, false), Bytes::new(), false));
    m.message(presence(Some(1), 80, 24));
    assert_eq!(m.message(ServerMsg::ControlRequested { by: 2 }).0, [Event::ControlRequested(kai())]);
}

#[test]
fn while_its_person_drives_from_another_window_the_driver_is_this_connection() {
    // D26: the lead is another connection of this one's person (both
    // marked driving): this client drives, and says it is it.
    let mut m = Mapper::default();
    m.attached(attaching((1, false), Bytes::new(), false));
    let members = vec![
        present(1, "me", yori_proto::Role::Owner, true, true),
        present(3, "me", yori_proto::Role::Owner, true, true),
        present(2, "kai", yori_proto::Role::Editor, true, false),
    ];
    let p = ServerMsg::Presence(Presence { members, driver: Some(3), cols: 80, rows: 24 });
    let events = m.message(p).0;
    assert_eq!(but_watchers(events.clone()), [Event::Driver(Some(me()))]);
    assert!(events.contains(&Event::Lead(false)), "it drives, but doesn't lead: {events:?}");
}

#[test]
fn who_asks_is_told_when_it_changes_and_how_an_ask_ended_is_named() {
    let mut m = Mapper::default();
    m.attached(attaching((1, false), Bytes::new(), false));
    let asks = |kai_asks: bool| {
        let members = vec![
            present(1, "me", yori_proto::Role::Owner, true, true),
            Present { asking: kai_asks, ..present(2, "kai", yori_proto::Role::Editor, true, false) },
        ];
        ServerMsg::Presence(Presence { members, driver: Some(1), cols: 80, rows: 24 })
    };
    let events = m.message(asks(true)).0;
    assert!(events.contains(&Event::Asking(vec![kai()])), "{events:?}");
    assert_eq!(m.message(asks(true)).0, [], "nothing changed");
    assert_eq!(m.message(asks(false)).0, [Event::Asking(vec![])]);
    let withdrawn = ServerMsg::AskWithdrawn { by: 2, outcome: yori_proto::AskOutcome::Unanswered };
    assert_eq!(m.message(withdrawn).0, [Event::AskWithdrawn { by: kai(), how: AskEnd::Unanswered }]);
    let moved = ServerMsg::AskEnded { outcome: yori_proto::AskOutcome::Moved { to: 2 } };
    assert_eq!(m.message(moved).0, [Event::AskEnded(AskEnd::Moved(kai()))]);
    for (outcome, end) in [
        (yori_proto::AskOutcome::Handed, AskEnd::Handed),
        (yori_proto::AskOutcome::TurnedDown { by: None }, AskEnd::TurnedDown { by: None }),
        (
            yori_proto::AskOutcome::TurnedDown {
                by: Some(yori_proto::Person { name: "kai".into(), fingerprint: None, you: false }),
            },
            AskEnd::TurnedDown { by: Some(Person { name: "kai".into(), fingerprint: None, is_you: false }) },
        ),
        (yori_proto::AskOutcome::Cancelled, AskEnd::Cancelled),
        (yori_proto::AskOutcome::Ended, AskEnd::Ended),
    ] {
        assert_eq!(m.message(ServerMsg::AskEnded { outcome }).0, [Event::AskEnded(end)]);
    }
    // Unread, only the latest of who asks waits for the app.
    let mut p = Pending::default();
    p.push(Event::Asking(vec![kai()]));
    p.push(Event::Asking(vec![]));
    assert_eq!(std::iter::from_fn(|| p.pop()).collect::<Vec<_>>(), [Event::Asking(vec![])]);
}

#[test]
fn the_end_of_a_terminal_ends_the_attachment_and_closed_ends_it() {
    let mut m = Mapper::default();
    assert_eq!(m.message(ServerMsg::Exited { code: Some(7) }), (vec![Event::Exited(Some(7))], After::End));
    assert_eq!(m.message(ServerMsg::Lost), (vec![Event::Lost], After::End));
    assert_eq!(m.message(ServerMsg::Closed), (vec![], After::Closed));
}

#[test]
fn a_redraw_after_catching_up_comes_after_the_size_it_has() {
    let mut m = Mapper::default();
    m.attached(attaching((1, false), Bytes::new(), false));
    m.message(presence(Some(2), 80, 24));
    // Caught up: the redraw, then the presence with the size it is at.
    assert_eq!(m.message(ServerMsg::Screen(Bytes::from_static(b"at 100x30"))), (vec![], After::Carry));
    let (events, _) = m.message(presence(Some(2), 100, 30));
    assert_eq!(events, [Event::Size { cols: 100, rows: 30 }, Event::Redraw(Bytes::from_static(b"at 100x30"))]);
    // Approximate, and a new driver: driver, size, redraw, approximate.
    m.message(ServerMsg::Screen(Bytes::from_static(b"rebuilt")));
    assert_eq!(m.message(ServerMsg::ScreenApproximate).0, []);
    let kai_to_me = but_watchers(m.message(presence(Some(1), 90, 20)).0);
    assert_eq!(
        kai_to_me,
        [
            Event::Driver(Some(me())),
            Event::Size { cols: 90, rows: 20 },
            Event::Redraw(Bytes::from_static(b"rebuilt")),
            Event::Approximate
        ]
    );
}

#[test]
fn a_held_redraw_goes_before_anything_but_its_presence() {
    let mut m = Mapper::default();
    m.attached(attaching((1, false), Bytes::new(), false));
    m.message(ServerMsg::Screen(Bytes::from_static(b"redraw")));
    let notice = ServerMsg::Error { id: None, message: "the screen is too big to send".into() };
    let (events, _) = m.message(notice);
    assert_eq!(
        events,
        [Event::Redraw(Bytes::from_static(b"redraw")), Event::Error("the screen is too big to send".into())]
    );
    let output = ServerMsg::Output(Bytes::from_static(b"x"));
    assert_eq!(m.message(output).0, [Event::Output(Bytes::from_static(b"x"))]);
    assert_eq!(m.message(ServerMsg::ScreenApproximate).0, [Event::Approximate], "nothing held");
}

#[test]
fn an_agents_status_is_passed_on_as_the_daemon_said_it() {
    let mut m = Mapper::default();
    m.attached(attaching((1, false), Bytes::new(), false));
    let status = yori_proto::AgentStatus {
        state: Some(yori_proto::AgentState::Blocked),
        needs: Some(yori_proto::AgentNeeds::Auth),
        app: Some("cargo".into()),
        turn: 2,
        live: true,
    };
    assert_eq!(m.message(ServerMsg::AgentStatus(status.clone())).0, [Event::Agent(status)]);
}

#[test]
fn unread_changes_of_driver_and_size_keep_only_the_latest_driver_first() {
    let mut p = Pending::default();
    p.push(Event::Output(Bytes::from_static(b"x")));
    for rows in 0..3000u16 {
        p.push(Event::Size { cols: 80, rows: 24 + rows % 2 });
    }
    p.push(Event::Driver(Some(kai())));
    p.push(Event::Size { cols: 100, rows: 30 });
    let events: Vec<Event> = std::iter::from_fn(|| p.pop()).collect();
    assert_eq!(
        events,
        [Event::Output(Bytes::from_static(b"x")), Event::Driver(Some(kai())), Event::Size { cols: 100, rows: 30 }]
    );
    // Bytes between them keep both, in order.
    p.push(Event::Size { cols: 80, rows: 24 });
    p.push(Event::Output(Bytes::from_static(b"y")));
    p.push(Event::Size { cols: 90, rows: 24 });
    assert_eq!(std::iter::from_fn(|| p.pop()).count(), 3);
}

#[test]
fn asks_to_drive_and_errors_waiting_for_the_app_are_bounded() {
    let mut p = Pending::default();
    for _ in 0..100 {
        p.push(Event::ControlRequested(kai()));
    }
    for i in 0..100 {
        p.push(Event::Error(format!("refused {i}")));
    }
    let events: Vec<Event> = std::iter::from_fn(|| p.pop()).collect();
    assert_eq!(events.len(), 1 + MAX_ERRORS);
    assert_eq!(events[0], Event::ControlRequested(kai()), "kai's ask, once");
    assert_eq!(events[1], Event::Error("refused 84".into()), "the latest errors");
    // Once it has been told, a new ask is told again.
    p.push(Event::ControlRequested(kai()));
    assert_eq!(p.pop(), Some(Event::ControlRequested(kai())));
}

#[test]
fn credit_is_granted_for_what_was_fed_and_each_messages_64_once_it_is_all_fed() {
    let mut o = Owed::default();
    assert_eq!(o.sent(100), 0);
    assert_eq!(o.sent(10), 0);
    assert_eq!(o.sent(0), 64, "an empty message is granted at once");
    assert_eq!(o.fed(60), 60);
    assert_eq!(o.fed(40), 40 + 64);
    assert_eq!(o.fed(10), 10 + 64);
    assert_eq!(o.fed(5), 0, "nothing more was sent");
    // A channel that went: what it sent is fed, and owes nothing.
    o.sent(50);
    o.forget();
    o.sent(20);
    assert_eq!(o.fed(70), 20 + 64);
}
