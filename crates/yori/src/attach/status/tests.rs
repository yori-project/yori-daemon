use super::*;
use crate::attach::crop::{self, Origin};
use yori_client::MemberId;

fn member(id: u64, name: &str, role: Role, you: bool) -> Member {
    Member {
        id: MemberId::for_tests(id),
        name: name.into(),
        fingerprint: None,
        role,
        is_you: you,
        counted_as: None,
        this_connection: false,
    }
}

/// Alice (1), this machine's owner, and Bob (2), an editor, watch the
/// terminal; the window is `me`'s, and `driver` drives.
fn status(me: u64, driver: Option<u64>) -> Status {
    let mut s = Status::new("pair".into(), None);
    let (alice, bob) = (member(1, "alice", Role::Owner, me == 1), member(2, "bob", Role::Editor, me == 2));
    let driver = driver.map(|d| if d == 1 { alice.clone() } else { bob.clone() });
    s.hear(&Event::Watchers(vec![alice, bob]));
    s.hear(&Event::Driver(driver));
    s
}

fn shown(size: (u16, u16), window: (u16, u16), output: &[u8]) -> Shown {
    let mut s = Shown::new(size).unwrap();
    s.window = window;
    s.crop = (!crop::fits(window, size)).then_some(Origin::default());
    s.copy.feed(output);
    s
}

#[test]
fn the_status_has_the_programs_title_in_it() {
    let s = shown((80, 24), (80, 24), b"\x1b]2;make\x07");
    assert_eq!(status(1, Some(2)).line(&s), "yori pair · make · bob drives · with bob · ^] ? keys");
    // Before anyone is known to be here.
    assert_eq!(Status::new("pair".into(), None).line(&s), "yori pair · make · ^] ? keys");
    // No title, or an empty one: just yori's.
    let s = shown((80, 24), (80, 24), b"\x1b]2;make\x07\x1b]2;\x07");
    assert_eq!(status(1, Some(1)).line(&s), "yori pair · you drive · with bob · ^] ? keys");
    assert_eq!(status(1, None).line(&s), "yori pair · nobody drives · type to drive · with bob · ^] ? keys");
}

#[test]
fn the_status_says_its_agents_state_after_the_programs_title() {
    // The client crate's words for this person.
    let s = shown((80, 24), (80, 24), b"\x1b]2;make\x07");
    let mut st = status(1, Some(1));
    st.agent = Some(yori_client::agents::State::NeedsYou);
    assert_eq!(st.line(&s), "yori pair · make · Needs you · you drive · with bob · ^] ? keys");
    st.agent = Some(yori_client::agents::State::Finished);
    assert_eq!(st.line(&s), "yori pair · make · Finished · you drive · with bob · ^] ? keys");
}

#[test]
fn another_window_of_this_person_is_you_not_someone_with_you() {
    // The owner's two windows (D26): the client crate says both are you.
    let mut s = Status::new("pair".into(), None);
    let (me, desktop) = (member(1, "alice", Role::Owner, true), member(2, "desktop", Role::Owner, true));
    s.hear(&Event::Watchers(vec![me.clone(), desktop.clone()]));
    s.hear(&Event::Driver(Some(me.clone())));
    let w = shown((80, 24), (80, 24), b"");
    assert_eq!(s.line(&w), "yori pair · you drive · ^] ? keys");
    // Kai, an editor, watches too: he is named.
    s.hear(&Event::Watchers(vec![me, desktop, member(3, "kai", Role::Editor, false)]));
    assert_eq!(s.line(&w), "yori pair · you drive · with kai · ^] ? keys");
}

#[test]
fn one_ask_is_one_asker_however_many_windows_show_it_and_an_askers_keys_say_t_cancels() {
    // Kai asks Alice from his window 4; his window 5 shows him asking too
    // (an older daemon's every window of the asker, D26).
    let kai = |id, you| Member {
        fingerprint: Fingerprint::parse("0404040404040404"),
        ..member(id, "kai", Role::Editor, you)
    };
    let mut alice = status(1, Some(1));
    let watchers = |you: bool| vec![member(1, "alice", Role::Owner, !you), kai(4, you), kai(5, you)];
    alice.hear(&Event::Watchers(watchers(false)));
    alice.hear(&Event::Asking(vec![kai(4, false), kai(5, false)]));
    assert_eq!(alice.presence.askers().len(), 1);
    let s = shown((80, 24), (80, 24), b"");
    assert_eq!(alice.line(&s), "yori pair · you drive · with kai, kai · kai asks to drive: ^] y · ^] ? keys");
    // His other window: asking, so its keys say `^] t` cancels.
    let mut window = Status::new("pair".into(), None);
    window.hear(&Event::Watchers(watchers(true)));
    window.hear(&Event::Driver(Some(member(1, "alice", Role::Owner, false))));
    window.hear(&Event::Asking(vec![kai(4, true)]));
    assert!(window.presence.is_asking());
    assert_eq!(window.keys_go_nowhere(), "alice drives: your keys go nowhere · ^] t cancels");
    assert_eq!(window.line(&s), "yori pair · alice drives · with alice · asked alice: ^] t cancels · ^] ? keys");
}

#[test]
fn two_watchers_of_one_name_are_told_apart_by_their_fingerprints() {
    let mut s = Status::new("pair".into(), None);
    let kai = |id, f: &str| Member { fingerprint: Fingerprint::parse(f), ..member(id, "kai", Role::Editor, false) };
    s.hear(&Event::Watchers(vec![
        member(1, "me", Role::Owner, true),
        kai(2, "4f2c91d077aba91e"),
        kai(3, "77ab00000000c013"),
    ]));
    s.hear(&Event::Driver(Some(kai(2, "4f2c91d077aba91e"))));
    let line = s.line(&shown((80, 24), (80, 24), b""));
    assert_eq!(
        line,
        "yori pair · kai (4f2c 91d0 77ab a91e) drives · with kai (4f2c 91d0 77ab a91e), kai (77ab 0000 0000 c013) · ^] ? keys"
    );
}

#[test]
fn news_names_one_of_two_people_of_one_name_by_their_fingerprint() {
    // The client crate's words, with attach's own labels for people.
    let mut s = Status::new("pair".into(), None);
    let kai = |id, f: &str| Member { fingerprint: Fingerprint::parse(f), ..member(id, "kai", Role::Editor, false) };
    let me = member(1, "me", Role::Owner, true);
    s.hear(&Event::Watchers(vec![me.clone(), kai(2, "4f2c91d077aba91e"), kai(3, "77ab00000000c013")]));
    s.hear(&Event::Driver(Some(me.clone())));
    let person = |m: &Member| Person {
        name: m.name.clone(),
        fingerprint: m.fingerprint,
        is_you: m.is_you,
        is_this_device: false,
    };
    let took = yori_client::ControlMove {
        from: Some(person(&me)),
        to: Some(person(&kai(2, "4f2c91d077aba91e"))),
        how: yori_client::ControlHow::Took,
    };
    s.hear(&Event::ControlMoved(took));
    assert_eq!(s.note.as_deref(), Some("kai (4f2c 91d0 77ab a91e) took control"));
}

#[test]
fn what_the_dials_say_is_the_note_only_while_no_other_note_is_up() {
    let mut status = Status::new("pair on studio".into(), Some("studio".into()));
    assert!(status.dials_said("yori: no socket to reach the relay from on this network".into()));
    assert_eq!(status.note.as_deref(), Some("yori: no socket to reach the relay from on this network"));
    assert!(status.dials_said("yori: a socket to reach the relay from again".into()), "a line of theirs kept");
    status.note = Some("studio isn't answering: keys typed now may arrive late".into());
    assert!(!status.dials_said("yori: a socket to reach the relay from again".into()));
    assert_eq!(status.note.as_deref(), Some("studio isn't answering: keys typed now may arrive late"));
}

#[test]
fn a_long_or_odd_program_title_is_tidied() {
    assert_eq!(program_title("  vim\tnotes.md  ").as_deref(), Some("vim notes.md"));
    assert_eq!(program_title(" \t "), None);
    let long = "x".repeat(100);
    assert_eq!(program_title(&long).unwrap().chars().count(), MAX_PROGRAM_TITLE + 1);
}

#[test]
fn the_status_says_when_the_window_is_cropped() {
    let s = shown((120, 40), (80, 24), b"");
    assert_eq!(
        status(1, Some(2)).line(&s),
        "yori pair · bob drives · with bob · screen is 120×40, cropped · ^] ? keys"
    );
    // A bigger window shows it all: the size is said, nothing is cropped.
    let s = shown((60, 20), (80, 24), b"");
    assert_eq!(status(1, Some(2)).line(&s), "yori pair · bob drives · with bob · screen is 60×20 · ^] ? keys");
    // The driver's terminal is their window's size: nothing to say.
    let s = shown((80, 24), (80, 24), b"");
    assert_eq!(status(1, Some(1)).line(&s), "yori pair · you drive · with bob · ^] ? keys");
}

#[test]
fn a_presence_clears_the_note_and_keys_that_go_nowhere_say_what_to_do() {
    let mut bob = status(2, Some(1));
    assert_eq!(bob.keys_go_nowhere(), "alice drives: your keys go nowhere · ^] t ask");
    bob.hear(&Event::KeysGoNowhere { driver: None });
    assert_eq!(bob.note.as_deref(), Some("alice drives: your keys go nowhere · ^] t ask"));
    // The size, or which of the driver's windows leads, says nothing
    // over it: they come with the move a note tells.
    bob.hear(&Event::Size { cols: 90, rows: 30 });
    bob.hear(&Event::Lead(false));
    assert_eq!(bob.note.as_deref(), Some("alice drives: your keys go nowhere · ^] t ask"));
    // Nor who looks at it, which the title doesn't show.
    bob.hear(&Event::Looking(vec![member(1, "alice", Role::Owner, false)]));
    assert_eq!(bob.note.as_deref(), Some("alice drives: your keys go nowhere · ^] t ask"));
    bob.hear(&Event::Driver(None));
    assert_eq!(bob.note, None, "who drives changed: the note has had its say");
    assert_eq!(status(1, Some(2)).keys_go_nowhere(), "bob drives: your keys go nowhere · ^] t take");
    let mut viewer = Status::new("pair".into(), None);
    viewer.hear(&Event::Watchers(vec![member(3, "vera", Role::Viewer, true)]));
    viewer.hear(&Event::Driver(None));
    assert_eq!(viewer.keys_go_nowhere(), "you're watching: viewers can't drive");
    assert!(!viewer.takes_typing(), "a viewer's key never takes");
    assert!(status(2, None).takes_typing(), "nobody drives: an editor's first key takes it");
    assert!(!Status::new("pair".into(), None).takes_typing(), "not before who drives is told");
}

/// S-068: Kai hands back to Alice, and what follows the news changes
/// nothing the title says (her app's pane looking, another window of
/// hers, the size, Kai's lead moving between his windows): the note
/// stays until the title has something new to say.
#[test]
fn the_note_stays_until_the_title_has_something_new_to_say() {
    use yori_client::{ControlHow, ControlMove};
    let alice = |id| member(id, "alice", Role::Owner, true);
    let kai = |id| member(id, "kai", Role::Editor, false);
    let called = |m: &Member| Person {
        name: m.name.clone(),
        fingerprint: m.fingerprint,
        is_you: m.is_you,
        is_this_device: false,
    };
    let mut s = Status::new("api on studio".into(), Some("studio".into()));
    s.hear(&Event::Watchers(vec![alice(1), kai(2)]));
    s.hear(&Event::Driver(Some(kai(2))));
    let back = ControlMove { from: Some(called(&kai(2))), to: Some(called(&alice(1))), how: ControlHow::HandedBack };
    s.hear(&Event::Driver(Some(alice(1))));
    s.hear(&Event::ControlMoved(back));
    let note = Some("kai handed back: you drive");
    assert_eq!(s.note.as_deref(), note);
    let after = [
        // Her app's pane, started again, looks at it.
        Event::Looking(vec![alice(3)]),
        // Another window of hers watches it: still only Kai is with her.
        Event::Watchers(vec![alice(1), kai(2), alice(3)]),
        Event::Lead(true),
        Event::Size { cols: 100, rows: 30 },
        Event::Looking(vec![alice(3), kai(2)]),
    ];
    for event in &after {
        s.hear(event);
        assert_eq!(s.note.as_deref(), note, "after {event:?}");
    }
    // Who is here changes: the title says so, and the note has had its say.
    s.hear(&Event::Watchers(vec![alice(1), kai(2), alice(3), member(4, "bob", Role::Editor, false)]));
    assert_eq!(s.note, None);

    // Kai drives from two windows; his lead moving from one to the
    // other still says "kai drives".
    let mut s = Status::new("api".into(), None);
    let bob = member(6, "bob", Role::Editor, false);
    s.hear(&Event::Watchers(vec![alice(1), kai(2), kai(5), bob.clone()]));
    s.hear(&Event::Driver(Some(kai(2))));
    s.hear(&Event::KeysGoNowhere { driver: None });
    let note = Some("kai drives: your keys go nowhere · ^] t take");
    assert_eq!(s.note.as_deref(), note);
    s.hear(&Event::Driver(Some(kai(5))));
    assert_eq!(s.note.as_deref(), note, "the same person drives");
    // Bob asks Kai: only the driver's title shows who asks.
    s.hear(&Event::Asking(vec![bob.clone()]));
    assert_eq!(s.note.as_deref(), note, "bob asks kai: her title doesn't show it");
    // Her role is what her keys may do: the note words it.
    s.hear(&Event::Watchers(vec![member(1, "alice", Role::Editor, true), kai(2), kai(5), bob]));
    assert_eq!(s.note, None, "her role changed: what her keys may do with it");
}
