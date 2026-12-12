use super::*;
use crate::{ControlMove, Fingerprint, TerminalId};

fn kai() -> Person {
    Person {
        name: "kai".into(),
        fingerprint: Some(Fingerprint::parse("0404040404040404").unwrap()),
        is_you: false,
        is_this_device: false,
    }
}

fn laptop() -> Person {
    Person {
        name: "laptop".into(),
        fingerprint: Some(Fingerprint::parse("0101010101010101").unwrap()),
        is_you: true,
        is_this_device: false,
    }
}

fn control(from: Option<Person>, to: Option<Person>, how: ControlHow) -> Happened {
    Happened::Control {
        terminal: TerminalId::new("#0000000000000001"),
        address: "api/1".into(),
        moved: ControlMove { from, to, how },
    }
}

#[test]
fn each_entry_is_one_plain_line_naming_who_did_what() {
    let lines = [
        (Happened::Joined { who: kai(), role: Role::Editor, invite: None }, "kai joined as an editor"),
        (
            Happened::Joined { who: kai(), role: Role::Editor, invite: Some(crate::sharing::InviteId(9)) },
            "kai joined with a key code, as an editor",
        ),
        (Happened::Left { who: kai() }, "kai left"),
        (control(Some(laptop()), Some(kai()), ControlHow::Took), "kai took control of api/1 from laptop"),
        (control(Some(laptop()), Some(kai()), ControlHow::Handed { by: laptop() }), "laptop handed api/1 to kai"),
        (control(Some(kai()), Some(laptop()), ControlHow::HandedBack), "kai handed api/1 back to laptop"),
        (control(None, Some(kai()), ControlHow::Attached), "kai drives api/1"),
        (control(Some(kai()), None, ControlHow::DriverLeft), "kai left api/1: nobody drives"),
        (
            control(Some(kai()), None, ControlHow::Lowered { by: Some(laptop()), by_an_owner: true }),
            "kai stopped driving api/1: laptop made them a viewer",
        ),
        (
            Happened::Role { who: kai(), was: Some(Role::Editor), now: Some(Role::Viewer), by: Some(laptop()) },
            "laptop made kai a viewer",
        ),
        (
            Happened::Role { who: kai(), was: Some(Role::Viewer), now: None, by: Some(laptop()) },
            "laptop removed kai (viewer)",
        ),
        (
            Happened::Role { who: kai(), was: Some(Role::Viewer), now: None, by: Some(kai()) },
            "kai gave up their access",
        ),
        (
            Happened::InviteMade {
                invite: crate::sharing::InviteId(9),
                by: laptop(),
                role: Role::Editor,
                seconds: 600,
            },
            "laptop made a key code (watch and drive when handed control, works for 10 min)",
        ),
        (
            Happened::InviteUsed { invite: crate::sharing::InviteId(9), by: kai(), role: Role::Editor },
            "kai was let in with a key code, as an editor",
        ),
        (Happened::Dropped { entries: 1000 }, "earlier history was dropped (1,000 entries)"),
        (Happened::SessionEnded, "the session ended"),
        (
            Happened::HelperStarted {
                terminal: crate::TerminalId::new("#2"),
                address: "api/t".into(),
                parent: crate::TerminalId::new("#1"),
                parent_address: "api/1".into(),
                by: kai(),
            },
            "api/1 (kai) started helper api/t",
        ),
        (
            Happened::TypedInto {
                terminal: crate::TerminalId::new("#2"),
                address: "api/2".into(),
                by: kai(),
                from: Some(crate::TerminalId::new("#1")),
                from_address: Some("api/1".into()),
                times: 1,
                last: 0,
            },
            "api/1 (kai) typed into api/2",
        ),
        (
            Happened::TypedInto {
                terminal: crate::TerminalId::new("#2"),
                address: "api/2".into(),
                by: kai(),
                from: Some(crate::TerminalId::new("#1")),
                from_address: Some("api/1".into()),
                times: 12,
                last: 0,
            },
            "api/1 (kai) typed into api/2 (12 times)",
        ),
        (
            Happened::TypedInto {
                terminal: crate::TerminalId::new("#2"),
                address: "api/2".into(),
                by: laptop(),
                from: None,
                from_address: None,
                times: 1_500,
                last: 0,
            },
            "laptop typed into api/2 as an agent does (1,500 times)",
        ),
        (Happened::TypingDropped { entries: 1 }, "earlier typing was dropped (1 entry)"),
        (
            Happened::TakenPrivate {
                terminal: crate::TerminalId::new("#2"),
                address: "api/2".into(),
                to: "api-2/2".into(),
                by: laptop(),
            },
            "laptop moved api/2 to a private session (api-2/2)",
        ),
        (
            control(Some(kai()), None, ControlHow::TakenPrivate { by: laptop() }),
            "kai stopped driving api/1: laptop moved it to a private session",
        ),
    ];
    for (what, want) in lines {
        assert_eq!(line(&what), want);
    }
}

fn mia() -> Person {
    Person {
        name: "mia".into(),
        fingerprint: Some(Fingerprint::parse("0909090909090909").unwrap()),
        is_you: false,
        is_this_device: false,
    }
}

fn invite_ended(how: crate::sharing::InviteEnd, by: Option<Person>) -> Happened {
    Happened::InviteEnded { invite: crate::sharing::InviteId(9), how, by }
}

fn at_terminal() -> (TerminalId, String) {
    (TerminalId::new("#0000000000000001"), "api/1".into())
}

#[test]
fn every_other_entry_is_worded_too() {
    use crate::sharing::InviteEnd;
    let (terminal, address) = at_terminal();
    let lowered = |by, by_an_owner| ControlHow::Lowered { by, by_an_owner };
    let lines = [
        (Happened::Role { who: kai(), was: None, now: Some(Role::Viewer), by: None }, "kai is a viewer now"),
        (Happened::Role { who: kai(), was: None, now: None, by: Some(laptop()) }, "laptop removed kai"),
        (Happened::Role { who: kai(), was: Some(Role::Editor), now: None, by: None }, "kai no longer has access"),
        (
            Happened::InviteMade {
                invite: crate::sharing::InviteId(9),
                by: laptop(),
                role: Role::Viewer,
                seconds: 3600,
            },
            "laptop made a key code (watch only, works for 1 h)",
        ),
        (
            Happened::InviteMade { invite: crate::sharing::InviteId(9), by: laptop(), role: Role::Owner, seconds: 45 },
            "laptop made a key code (watch and drive when handed control, works for 45 s)",
        ),
        (invite_ended(InviteEnd::Revoked, Some(laptop())), "laptop revoked an unused key code"),
        (invite_ended(InviteEnd::Revoked, None), "an unused key code was revoked"),
        (invite_ended(InviteEnd::Expired, None), "an unused key code expired"),
        (invite_ended(InviteEnd::Failed, None), "a key code was revoked after 3 failed joins"),
        (invite_ended(InviteEnd::SessionEnded, None), "an unused key code ended with the session"),
        (invite_ended(InviteEnd::Used { by: "kai".into() }, None), "a key code was used by kai"),
        (invite_ended(InviteEnd::Said("its time ran out".into()), None), "a key code ended: its time ran out"),
        (invite_ended(InviteEnd::Disconnected, None), "a key code ended"),
        (control(None, Some(kai()), ControlHow::Took), "kai took control of api/1"),
        (control(Some(laptop()), None, ControlHow::Took), "nobody drives api/1"),
        (control(Some(mia()), Some(kai()), ControlHow::Handed { by: laptop() }), "laptop handed api/1 from mia to kai"),
        (control(None, Some(kai()), ControlHow::Handed { by: laptop() }), "laptop handed api/1 to kai"),
        (control(Some(mia()), None, ControlHow::Handed { by: laptop() }), "nobody drives api/1"),
        (control(Some(kai()), None, ControlHow::HandedBack), "kai handed api/1 back: nobody drives"),
        (control(None, Some(kai()), ControlHow::HandedBack), "kai drives api/1"),
        (control(None, Some(kai()), ControlHow::FirstKey), "kai drives api/1: their keys took it"),
        (control(Some(kai()), None, ControlHow::FirstKey), "nobody drives api/1"),
        (control(Some(kai()), None, ControlHow::Attached), "nobody drives api/1"),
        (control(Some(kai()), None, ControlHow::Released), "kai stopped driving api/1"),
        (control(None, Some(mia()), ControlHow::Released), "mia drives api/1"),
        (control(None, None, ControlHow::DriverLeft), "nobody drives api/1"),
        (control(Some(kai()), None, lowered(None, true)), "kai stopped driving api/1: an owner made them a viewer"),
        (control(Some(kai()), None, lowered(None, false)), "kai stopped driving api/1: they're a viewer now"),
        (control(None, Some(mia()), lowered(None, false)), "mia drives api/1"),
        (control(Some(kai()), None, ControlHow::Ended), "kai stopped driving api/1: it ended"),
        (control(None, None, ControlHow::Ended), "nobody drives api/1"),
        (control(None, Some(mia()), ControlHow::TakenPrivate { by: laptop() }), "mia drives api/1"),
        (
            Happened::TerminalStarted {
                terminal: terminal.clone(),
                address: address.clone(),
                by: Some(kai()),
                command: String::new(),
                conversation: None,
                folder: None,
            },
            "kai started api/1",
        ),
        (
            Happened::TerminalStarted {
                terminal: terminal.clone(),
                address: address.clone(),
                by: Some(kai()),
                command: "vim".into(),
                conversation: None,
                folder: None,
            },
            "kai started api/1 (vim)",
        ),
        (
            Happened::TerminalStarted {
                terminal: terminal.clone(),
                address: address.clone(),
                by: None,
                command: "zsh".into(),
                conversation: None,
                folder: None,
            },
            "api/1 came back as a fresh shell (kept)",
        ),
        (
            Happened::TerminalEnded { terminal: terminal.clone(), address: address.clone(), code: Some(0), by: None },
            "api/1 ended (exit 0)",
        ),
        (
            Happened::TerminalEnded { terminal: terminal.clone(), address: address.clone(), code: None, by: None },
            "api/1 ended by a signal",
        ),
        (
            Happened::TerminalEnded {
                terminal: terminal.clone(),
                address: address.clone(),
                code: Some(129),
                by: Some(kai()),
            },
            "kai ended api/1 (exit 129)",
        ),
        (
            Happened::TerminalEnded {
                terminal: terminal.clone(),
                address: address.clone(),
                code: None,
                by: Some(kai()),
            },
            "kai ended api/1",
        ),
        (
            Happened::TerminalLost { terminal: terminal.clone(), address: address.clone() },
            "api/1 was lost: its holder stopped",
        ),
        (
            Happened::TerminalRemoved { terminal: terminal.clone(), address: address.clone(), by: Some(kai()) },
            "kai removed api/1",
        ),
        (
            Happened::TerminalRemoved { terminal: terminal.clone(), address: address.clone(), by: None },
            "api/1 was removed: the oldest of too many that ended",
        ),
        (
            Happened::TerminalKept { terminal: terminal.clone(), address: address.clone(), keep: true, by: kai() },
            "kai kept api/1",
        ),
        (
            Happened::TerminalKept { terminal: terminal.clone(), address: address.clone(), keep: false, by: kai() },
            "kai stopped keeping api/1",
        ),
        (Happened::Dropped { entries: 1 }, "earlier history was dropped (1 entry)"),
        (Happened::TypingDropped { entries: 2_000_000 }, "earlier typing was dropped (2,000,000 entries)"),
    ];
    for (what, want) in lines {
        assert_eq!(line(&what), want, "{what:?}");
    }
}

#[test]
fn every_entry_names_its_people_first_the_one_who_did_it() {
    let names = |what: &Happened| people(what).iter().map(|p| p.name.clone()).collect::<Vec<_>>();
    let lowered = control(Some(kai()), Some(mia()), ControlHow::Lowered { by: Some(laptop()), by_an_owner: true });
    assert_eq!(names(&lowered), ["laptop", "kai", "mia"]);
    let unnamed = control(Some(kai()), Some(mia()), ControlHow::Lowered { by: None, by_an_owner: true });
    assert_eq!(names(&unnamed), ["kai", "mia"]);
    assert_eq!(names(&control(Some(kai()), Some(mia()), ControlHow::FirstKey)), ["mia", "kai"]);
    assert_eq!(names(&control(Some(kai()), Some(mia()), ControlHow::Attached)), ["mia", "kai"]);
    assert_eq!(names(&control(Some(kai()), Some(mia()), ControlHow::Released)), ["kai", "mia"]);
    assert_eq!(names(&control(None, None, ControlHow::Ended)), Vec::<String>::new());
    let role = Happened::Role { who: kai(), was: None, now: Some(Role::Viewer), by: Some(laptop()) };
    assert_eq!(names(&role), ["laptop", "kai"]);
    let gave_up = Happened::Role { who: kai(), was: Some(Role::Viewer), now: None, by: Some(kai()) };
    assert_eq!(names(&gave_up), ["kai"], "each person once");
    let (terminal, address) = at_terminal();
    let removed = Happened::TerminalRemoved { terminal, address, by: None };
    assert!(names(&removed).is_empty());
    assert_eq!(names(&Happened::Left { who: mia() }), ["mia"]);
    // Without a key, people are told apart only by whether they are this
    // client's own: two windows of the same side are one person.
    let socket = |is_you| Person { name: "me".into(), fingerprint: None, is_you, is_this_device: false };
    let both = control(Some(socket(true)), Some(socket(true)), ControlHow::Took);
    assert_eq!(names(&both), ["me"]);
    let others = control(Some(socket(false)), Some(socket(false)), ControlHow::Took);
    assert_eq!(names(&others), ["me"]);
}

#[test]
fn a_line_shows_each_person_once_the_one_who_did_it_first() {
    let took = control(Some(laptop()), Some(kai()), ControlHow::Took);
    assert_eq!(people(&took).iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["kai", "laptop"]);
    let handed = control(Some(laptop()), Some(kai()), ControlHow::Handed { by: laptop() });
    assert_eq!(people(&handed).iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["laptop", "kai"]);
    assert!(people(&Happened::SessionEnded).is_empty());
    let taken = control(Some(kai()), None, ControlHow::TakenPrivate { by: laptop() });
    assert_eq!(people(&taken).iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["laptop", "kai"]);
}

#[test]
fn times_are_civil_dates_at_an_offset() {
    // 2026-11-11 05:02:07 UTC, at +09:00.
    let t = Local::at(1_794_373_327, 9 * 3600);
    assert_eq!(t.stamp(), "2026-11-11 14:02:07");
    assert_eq!(t.time(), "14:02");
    assert_eq!(t.day_heading(), "Wednesday 11 November 2026");
    assert_eq!(Local::at(0, 0).stamp(), "1970-01-01 00:00:00");
    assert_eq!(Local::at(951_782_400, 0).date(), (2000, 2, 29));
}
