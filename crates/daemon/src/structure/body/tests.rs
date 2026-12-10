//! The structure file's body: Yori's own structure written and read back,
//! a later release's file written back around this release's edits (each
//! part and pin keeping what it carries wherever an edit moves it), what
//! this release can't show kept unseen and written back as it was, one
//! needing a feature this release lacks refused, and nothing removed ever
//! coming back.

use super::later::{body, folder, group, later_item, later_part, message, number, pane, session, split, tab, text};
use super::*;
use crate::structure::{Editing, Gone, arrange, edit_pins};
use crate::wire::yori::files::m1::structure_file::SessionTabs as SessionEntry;
use yori_proto::structure::{MAX_PINS, MAX_TABS, RATIO_EVEN};
use yori_proto::{Arrange, Axis, Part, Pin, PinEdit};

const RIGHT: u64 = 1;
const DOWN: u64 = 2;

fn own_pane(id: u64, terminal: u64) -> Part {
    Part::Pane { id, terminal }
}

fn shown(tabs: Vec<Tab>) -> SessionTabs {
    SessionTabs { shown: tabs, kept: KeptTabs::default() }
}

/// Two sessions, one with a tab split twice, and a pin and a group.
fn example() -> StructureFile {
    let split = |id, axis, ratio| Part::Split { id, axis, ratio };
    let nested = vec![
        split(201, Axis::Right, 2500),
        own_pane(202, 5),
        split(203, Axis::Down, RATIO_EVEN),
        own_pane(204, 2),
        own_pane(205, 3),
    ];
    let group = vec![Pin { id: 3, path: "/src/web".into() }, Pin { id: 4, path: "/src/docs".into() }];
    StructureFile {
        sessions: vec![
            (7, shown(vec![Tab { id: 100, parts: vec![own_pane(101, 1)] }, Tab { id: 200, parts: nested }])),
            (8, shown(vec![Tab { id: 300, parts: vec![own_pane(301, 4)] }])),
        ],
        pins: FilePins {
            shown: vec![
                Pinned::Pin(Pin { id: 1, path: "/src/api".into() }),
                Pinned::Group { id: 2, name: "work".into(), pins: group },
            ],
            kept: KeptPins::default(),
        },
        dropped: Default::default(),
    }
}

#[test]
fn a_structure_is_read_back_as_it_was_written() {
    let Written { bytes: written, kept, .. } = write(&example(), None).unwrap();
    let read = read(&written).unwrap();
    assert_eq!(read.file, example());
    assert_eq!((kept.not_understood(), read.unseen.len()), (0, 0), "{:?}", read.unseen);
    assert_eq!(write(&read.file, Some(&read.kept)).unwrap().bytes, written, "written again alike");
}

/// A title a later release gives a pane, which this release doesn't know.
fn title(text_of: &str) -> Vec<u8> {
    text(20, text_of)
}

/// Session 7 as a later release writes it: tab 100 split twice, each pane
/// titled; tab 150 holding a part of a kind this release doesn't know; and
/// tab 200, with a field this release doesn't know.
fn later_session(tabs: &[u64]) -> Vec<u8> {
    let tab_100 = tab(
        100,
        &[
            split(101, RIGHT, 2500, 102, 103),
            pane(102, 1, &title("left")),
            split(103, DOWN, 5000, 104, 105),
            pane(104, 2, &title("top")),
            pane(105, 3, &title("bottom")),
        ],
        &[],
    );
    let tab_150 = tab(150, &[split(151, RIGHT, 5000, 152, 153), pane(152, 4, &[]), later_part(153)], &[]);
    let tab_200 = tab(200, &[pane(201, 5, &[])], &text(30, "a later field"));
    let all = [(100, tab_100), (150, tab_150), (200, tab_200)];
    session(7, &all.into_iter().filter(|(id, _)| tabs.contains(id)).map(|(_, tab)| tab).collect::<Vec<_>>())
}

#[test]
fn a_later_releases_file_is_written_back_as_it_was_read() {
    let later = body(&[later_session(&[100, 150, 200])], &[], &number(40, 7));
    let read = read(&later).unwrap();
    let ids: Vec<u64> = read.file.sessions[0].1.shown.iter().map(|tab| tab.id).collect();
    assert_eq!(ids, [100, 200], "the tab holding a later part unseen");
    assert!(read.unseen[0].contains("tab #0000000000000096 is kept unseen"), "{:?}", read.unseen);
    assert_eq!(read.kept.not_understood(), 1, "the later part");
    assert_eq!(read.file.sessions[0].1.kept.unseen(), 1, "the tab holding it, counted");
    assert_eq!(write(&read.file, Some(&read.kept)).unwrap().bytes, later, "written back byte for byte");
}

#[test]
fn a_tab_kept_unseen_keeps_its_place_and_its_parts_when_the_tab_before_it_goes() {
    let later = body(&[later_session(&[100, 150, 200])], &[], &number(40, 7));
    let mut read = read(&later).unwrap();
    read.file.sessions[0].1.shown.remove(0);
    let written = write(&read.file, Some(&read.kept)).unwrap().bytes;
    assert_eq!(written, body(&[later_session(&[150, 200])], &[], &number(40, 7)), "first, as nothing before it is");
}

/// Session 7's tabs after `edit`, written back.
fn edited(later: &[u8], edit: &Arrange) -> Vec<u8> {
    let mut read = read(later).unwrap();
    let tabs = &mut read.file.sessions[0].1;
    let terminal = |id: u64| Some(format!("api/{id}"));
    let by = Editing { session: "api", terminal: &terminal, on: "laptop", kept: &tabs.kept };
    tabs.shown = arrange(&tabs.shown, &mut Gone::default(), edit, &by).unwrap();
    write(&read.file, Some(&read.kept)).unwrap().bytes
}

#[test]
fn a_pane_keeps_what_a_later_release_wrote_in_it_wherever_an_edit_moves_it() {
    let later = body(&[later_session(&[100])], &[], &[]);
    // Closing the top pane: the bottom one takes its split's place.
    let closed = edited(&later, &Arrange::ClosePane { pane: 104 });
    let tab_100 = tab(
        100,
        &[split(101, RIGHT, 2500, 102, 105), pane(102, 1, &title("left")), pane(105, 3, &title("bottom"))],
        &[],
    );
    assert_eq!(closed, body(&[session(7, &[tab_100])], &[], &[]));
    // Splitting the left pane: it goes into the new split.
    let split_left = Arrange::Split { pane: 102, axis: Axis::Down, split: 106, new: 107, terminal: 6 };
    let tab_100 = tab(
        100,
        &[
            split(101, RIGHT, 2500, 106, 103),
            split(106, DOWN, 5000, 102, 107),
            pane(102, 1, &title("left")),
            pane(107, 6, &[]),
            split(103, DOWN, 5000, 104, 105),
            pane(104, 2, &title("top")),
            pane(105, 3, &title("bottom")),
        ],
        &[],
    );
    assert_eq!(edited(&later, &split_left), body(&[session(7, &[tab_100])], &[], &[]));
}

/// A label a later release gives a pinned folder, and a mark it gives an
/// item, neither of which this release knows.
fn label(of: &str) -> Vec<u8> {
    text(20, of)
}

fn mark(of: &str) -> Vec<u8> {
    text(30, of)
}

/// The pins after `edit`, written back.
fn pins_edited(later: &[u8], edit: &PinEdit) -> Vec<u8> {
    let mut read = read(later).unwrap();
    let pins = &mut read.file.pins;
    pins.shown = edit_pins(&pins.shown, &pins.kept, &mut Gone::default(), edit, "laptop").unwrap();
    write(&read.file, Some(&read.kept)).unwrap().bytes
}

#[test]
fn a_pin_keeps_what_a_later_release_wrote_in_it_into_and_out_of_a_group() {
    let api = |group| folder(1, group, "/src/api", &label("api"), &mark("one"));
    let web = |group| folder(2, group, "/src/web", &label("web"), &[]);
    let later = body(&[], &[api(0), web(0)], &[]);
    let grouped = pins_edited(&later, &PinEdit::Group { pin: 1, onto: 2, group: 9 });
    assert_eq!(grouped, body(&[], &[group(9, "Group"), web(9), api(9)], &[]));
    let ungrouped = pins_edited(&grouped, &PinEdit::Ungroup { pin: 1, before: None });
    assert_eq!(ungrouped, body(&[], &[web(0), api(0)], &[]), "the group undone with one pin left");
}

#[test]
fn a_split_whose_axis_this_release_doesnt_know_keeps_its_tab_unseen_as_it_was() {
    let later_axis = 7;
    let tab_100 = tab(100, &[split(101, later_axis, 5000, 102, 103), pane(102, 1, &[]), pane(103, 2, &[])], &[]);
    let tab_200 = tab(200, &[pane(201, 3, &[])], &[]);
    let later = body(&[session(7, &[tab_100, tab_200])], &[], &[]);
    let read = read(&later).unwrap();
    let tabs = &read.file.sessions[0].1;
    assert_eq!(tabs.shown, [Tab { id: 200, parts: vec![own_pane(201, 3)] }]);
    assert!(tabs.kept.holds(101) && tabs.kept.shows(1) && tabs.kept.shows(2), "{:?}", tabs.kept);
    assert_eq!(tabs.kept.unseen(), 1);
    assert_eq!(write(&read.file, Some(&read.kept)).unwrap().bytes, later);
}

/// Tab 100: `depth` splits, each holding a pane and the next, down to a
/// last pane.
fn nested(depth: u64) -> Vec<u8> {
    let mut parts = Vec::new();
    for at in 0..depth {
        let id = 1000 + 2 * at;
        parts.push(split(id, RIGHT, 5000, id + 1, id + 2));
        parts.push(pane(id + 1, at + 1, &[]));
    }
    parts.push(pane(1000 + 2 * depth, depth + 1, &[]));
    tab(100, &parts, &[])
}

/// Read at any depth without recursing. Only a shallow one is written
/// back: the keeping helpers match a list's items one by one, so writing
/// one this long back takes minutes.
#[test]
fn a_tab_nested_past_the_bounds_is_kept_unseen_as_it_was_however_deep() {
    for depth in [9, 100_000] {
        let later = body(&[session(7, &[nested(depth)])], &[], &[]);
        let read = read(&later).unwrap();
        assert!(read.file.sessions[0].1.shown.is_empty(), "{depth}");
        assert!(read.unseen[0].contains("nested more than 8 deep"), "{depth}: {:?}", read.unseen);
        assert!(read.file.sessions[0].1.kept.shows(depth + 1), "{depth}");
    }
    let later = body(&[session(7, &[nested(9)])], &[], &[]);
    let read = read(&later).unwrap();
    assert_eq!(write(&read.file, Some(&read.kept)).unwrap().bytes, later, "written back as it was");
    let within = super::read(&body(&[session(7, &[nested(8)])], &[], &[])).unwrap();
    assert_eq!(within.file.sessions[0].1.shown.len(), 1, "8 deep is shown");
}

#[test]
fn tabs_and_pins_past_their_bounds_are_kept_unseen_and_written_back() {
    let tabs: Vec<Vec<u8>> = (1..=MAX_TABS as u64 + 1).map(|id| tab(id, &[pane(1000 + id, id, &[])], &[])).collect();
    let pins: Vec<Vec<u8>> =
        (1..=MAX_PINS as u64 + 1).map(|id| folder(5000 + id, 0, &format!("/p/{id}"), &[], &[])).collect();
    let later = body(&[session(7, &tabs)], &pins, &[]);
    let read = read(&later).unwrap();
    assert_eq!(read.file.sessions[0].1.shown.len(), MAX_TABS);
    assert_eq!(read.file.pins.shown.len(), MAX_PINS);
    assert!(read.unseen[0].contains("at most 64 tabs"), "{:?}", read.unseen);
    assert!(read.unseen[1].contains("at most 256 pins"), "{:?}", read.unseen);
    assert!(read.file.sessions[0].1.kept.shows(MAX_TABS as u64 + 1));
    assert!(read.file.pins.kept.pins(&format!("/p/{}", MAX_PINS + 1)));
    assert_eq!((read.file.sessions[0].1.kept.unseen(), read.file.pins.kept.unseen()), (1, 1), "each counted");
    assert_eq!(write(&read.file, Some(&read.kept)).unwrap().bytes, later);
}

#[test]
fn a_tab_whose_parts_arent_one_layout_is_kept_unseen_saying_why() {
    let cases = [
        (vec![pane(1, 1, &[]), pane(2, 2, &[])], "aren't one layout"),
        (vec![], "aren't one layout"),
        (vec![split(1, RIGHT, 5000, 2, 9), pane(2, 1, &[])], "which it lacks"),
        (vec![split(1, RIGHT, 5000, 2, 2), pane(2, 1, &[])], "is in two splits"),
        (vec![pane(1, 1, &[]), split(2, RIGHT, 5000, 3, 4), split(3, RIGHT, 5000, 2, 4)], "is in two splits"),
        (vec![pane(1, 1, &[]), split(2, RIGHT, 5000, 3, 3)], "is in two splits"),
        (vec![split(1, 0, 5000, 2, 3), pane(2, 1, &[]), pane(3, 2, &[])], "split #0000000000000001 has no axis"),
        (vec![split(1, RIGHT, 70_000, 2, 3), pane(2, 1, &[]), pane(3, 2, &[])], "ratio 70000 is past any ratio"),
        (vec![split(1, RIGHT, 0, 2, 3), pane(2, 1, &[]), pane(3, 2, &[])], "ratio is between 1 and 9999"),
        (vec![[number(1, 1), super::later::message(2, &[])].concat()], "neither a pane nor a split"),
    ];
    for (parts, said) in cases {
        let later = body(&[session(7, &[tab(100, &parts, &[])])], &[], &[]);
        let read = read(&later).unwrap();
        assert!(read.file.sessions[0].1.shown.is_empty(), "{said}");
        assert!(read.unseen.iter().any(|why| why.contains(said)), "{said}: {:?}", read.unseen);
        assert_eq!(write(&read.file, Some(&read.kept)).unwrap().bytes, later, "{said}");
    }
}

#[test]
fn a_group_holding_an_item_this_release_doesnt_understand_is_kept_unseen_with_its_pins() {
    let pins = [
        folder(1, 0, "/src/api", &[], &[]),
        group(2, "work"),
        folder(3, 2, "/src/web", &[], &[]),
        later_item(4, 2),
        later_item(5, 0),
        folder(6, 99, "/src/lost", &[], &[]),
        folder(7, 0, "relative", &[], &[]),
    ];
    let later = body(&[], &pins, &[]);
    let read = read(&later).unwrap();
    assert_eq!(read.file.pins.shown, [Pinned::Pin(Pin { id: 1, path: "/src/api".into() })]);
    let kept = &read.file.pins.kept;
    assert!((2..=7).all(|id| kept.holds(id)), "{kept:?}");
    assert!(kept.pins("/src/web") && kept.pins("/src/lost") && kept.pins("relative"), "{kept:?}");
    assert_eq!(read.unseen.len(), 3, "group 2, pin 6 and pin 7: {:?}", read.unseen);
    assert_eq!(kept.unseen(), 4, "group 2 with its pins, later item 5, pin 6 and pin 7");
    assert_eq!(write(&read.file, Some(&read.kept)).unwrap().bytes, later);
}

#[test]
fn a_pin_whose_path_isnt_utf8_is_one_this_release_doesnt_understand_kept_unseen_and_written_back() {
    let folder_not_utf8 = message(1, &message(1, b"/home/kai/caf\xe9"));
    let not_utf8 = [number(1, 1), number(2, 0), message(3, &folder_not_utf8)].concat();
    let later = body(&[], &[not_utf8, folder(2, 0, "/src/api", &[], &[])], &[]);
    let read = read(&later).unwrap();
    assert_eq!(read.file.pins.shown, [Pinned::Pin(Pin { id: 2, path: "/src/api".into() })]);
    assert!(read.file.pins.kept.holds(1) && read.file.pins.kept.unseen() == 1);
    assert_eq!(read.kept.not_understood(), 1, "said as an item this release can't understand");
    let first = write(&read.file, Some(&read.kept)).unwrap().bytes;
    let again = super::read(&first).unwrap();
    assert_eq!([first.clone(), write(&again.file, Some(&again.kept)).unwrap().bytes], [later.clone(), later]);
}

#[test]
fn a_session_whose_own_entry_this_release_doesnt_understand_is_kept_whole() {
    let read = session_read_whole();
    assert!(read.1.shown.is_empty() && read.1.kept.whole() && read.1.kept.holds(150) && read.1.kept.shows(4));
    assert_eq!(read.1.kept.unseen(), 1, "its one tab, counted");
    let file = StructureFile { sessions: vec![read], ..StructureFile::default() };
    assert_eq!(write::body(&file).unwrap().sessions, [], "the keeping helpers write it back, not this release");
}

#[test]
fn a_session_kept_whole_whose_tabs_this_release_cant_read_is_counted_kept_unseen() {
    // Its tabs in a field this release doesn't know (40), none in its own.
    let read = read_whole(&[number(1, 7), message(40, &tab(150, &[pane(151, 4, &[])], &[]))].concat());
    assert!(read.1.shown.is_empty() && read.1.kept.whole(), "{:?}", read.1.kept);
    assert_eq!(read.1.kept.unseen(), 1, "the entry, counted");
}

/// Session 7 read as if its own entry were one this release doesn't
/// understand, as a later release's could be.
fn session_read_whole() -> (u64, SessionTabs) {
    read_whole(&later_session(&[150]))
}

/// `entry`, session 7's, read as one this release doesn't understand.
fn read_whole(entry: &[u8]) -> (u64, SessionTabs) {
    let entry: SessionEntry = prost::Message::decode(entry).unwrap();
    let not_understood = NotUnderstoodItems([("sessions".to_string(), vec![7])].into());
    read_tabs::session(entry, &not_understood, &mut Vec::new())
}

#[test]
fn a_file_needing_a_feature_this_release_lacks_is_refused_before_anything_else_is_read() {
    let needing = [text(1, "holograms"), body(&[later_session(&[100])], &[], &[])].concat();
    let Err(NotRead::NeedsFeatures(needs)) = read(&needing) else { panic!("read") };
    assert_eq!(needs.lacking, ["holograms"]);
}

#[test]
fn what_a_write_leaves_out_never_comes_back_in_the_next() {
    let later = body(&[later_session(&[150, 200])], &[folder(1, 0, "/src/api", &label("api"), &[])], &[]);
    let read = read(&later).unwrap();
    let mut gone = read.file.clone();
    gone.sessions.clear();
    gone.pins.shown.clear();
    let after = write(&gone, Some(&read.kept)).unwrap().kept;
    // The session and the pin again, as new: nothing of before with them.
    let again = StructureFile {
        sessions: vec![(7, shown(vec![Tab { id: 300, parts: vec![own_pane(301, 1)] }]))],
        pins: FilePins { shown: vec![Pinned::Pin(Pin { id: 1, path: "/src/api".into() })], kept: KeptPins::default() },
        dropped: Default::default(),
    };
    let expected =
        body(&[session(7, &[tab(300, &[pane(301, 1, &[])], &[])])], &[folder(1, 0, "/src/api", &[], &[])], &[]);
    assert_eq!(write(&again, Some(&after)).unwrap().bytes, expected);
}

#[test]
fn a_session_dropped_and_back_before_the_write_lands_has_nothing_of_its_old_entry() {
    let later = body(&[[later_session(&[150, 200]), text(30, "a later field")].concat()], &[], &[]);
    let read = read(&later).unwrap();
    let back = StructureFile {
        sessions: vec![(7, shown(vec![Tab { id: 300, parts: vec![own_pane(301, 1)] }]))],
        dropped: [7].into(),
        ..StructureFile::default()
    };
    let expected = body(&[session(7, &[tab(300, &[pane(301, 1, &[])], &[])])], &[], &[]);
    assert_eq!(write(&back, Some(&read.kept)).unwrap().bytes, expected);
    let stayed = StructureFile { dropped: Default::default(), ..back };
    let carried = write(&stayed, Some(&read.kept)).unwrap().bytes;
    assert!(carried.ends_with(&text(30, "a later field")), "a session not dropped keeps its entry's fields");
}
