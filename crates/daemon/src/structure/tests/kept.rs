//! Edits beside what the structure file keeps unseen: no edit takes an id,
//! a terminal or a path a kept tab or pinned item holds, and a daemon's
//! next write never brings back what an earlier one left out.

use super::super::body::later::{body, folder, group, later_item, later_part, pane, session, split, tab, text};
use super::super::body::{self, KeptTabs, StructureFile};
use super::super::{Editing, Gone, arrange, edit_pins, file, load};
use super::{api_terminal, home_with};
use yori_proto::{Arrange, Axis, Part, Pin, PinEdit, Pinned, Tab};

/// Session 7's tabs kept unseen: tab 500 split into a pane of api/5 and a
/// part of a later kind.
fn kept_tabs() -> KeptTabs {
    let tab_500 = tab(500, &[split(501, 1, 5000, 502, 503), pane(502, 5, &[]), later_part(503)], &[]);
    let read = body::read(&body(&[session(7, &[tab_500])], &[], &[])).unwrap();
    read.file.sessions[0].1.kept.clone()
}

fn one_tab(id: u64, pane: u64, terminal: u64) -> Tab {
    Tab { id, parts: vec![Part::Pane { id: pane, terminal }] }
}

#[test]
fn no_edit_takes_an_id_or_a_terminal_a_tab_kept_unseen_holds() {
    let kept = kept_tabs();
    let terminal = api_terminal;
    let by = Editing { session: "api", terminal: &terminal, on: "laptop", kept: &kept };
    let edit = |tabs: &[Tab], edit: Arrange| arrange(tabs, &mut Gone::default(), &edit, &by).map_err(|e| e.to_string());
    let in_kept = "api/5 is in a pane of a later release's tab, kept as it is";
    let taken = |id: u64| format!("the id {} is taken: choose another", yori_proto::id_address(id));
    // The first tabs of a session whose only tabs are kept.
    assert_eq!(edit(&[], Arrange::Begin { tabs: vec![one_tab(100, 101, 5)] }).unwrap_err(), in_kept);
    assert_eq!(edit(&[], Arrange::Begin { tabs: vec![one_tab(500, 101, 1)] }).unwrap_err(), taken(500));
    assert_eq!(edit(&[], Arrange::Begin { tabs: vec![one_tab(100, 503, 1)] }).unwrap_err(), taken(503));
    let tabs = edit(&[], Arrange::Begin { tabs: vec![one_tab(100, 101, 1)] }).unwrap();
    // Every edit that names a new id or a terminal.
    let add = |tab, pane, terminal| Arrange::AddTab { tab, pane, terminal, before: None };
    assert_eq!(edit(&tabs, add(200, 201, 5)).unwrap_err(), in_kept);
    assert_eq!(edit(&tabs, add(200, 502, 2)).unwrap_err(), taken(502));
    let split = |split, new, terminal| Arrange::Split { pane: 101, axis: Axis::Down, split, new, terminal };
    assert_eq!(edit(&tabs, split(300, 301, 5)).unwrap_err(), in_kept);
    assert_eq!(edit(&tabs, split(501, 301, 2)).unwrap_err(), taken(501));
    assert_eq!(edit(&tabs, Arrange::Show { pane: 101, terminal: 5 }).unwrap_err(), in_kept);
    assert!(edit(&tabs, add(200, 201, 2)).is_ok(), "anything else is taken");
}

#[test]
fn no_pin_edit_takes_an_id_or_a_path_a_pinned_item_kept_unseen_holds() {
    let pins = [
        folder(1, 0, "/src/api", &[], &[]),
        folder(2, 0, "/src/docs", &[], &[]),
        later_item(3, 0),
        group(4, "work"),
        folder(5, 4, "/src/web", &[], &[]),
        later_item(6, 4),
        folder(7, 0, "relative", &[], &[]),
    ];
    let read = body::read(&body(&[], &pins, &[])).unwrap();
    let (shown, kept) = (read.file.pins.shown, read.file.pins.kept);
    let edit =
        |edit: PinEdit| edit_pins(&shown, &kept, &mut Gone::default(), &edit, "laptop").map_err(|e| e.to_string());
    let pin = |pin, path: &str| PinEdit::Pin { pin, path: path.into(), before: None };
    let taken = |id: u64| format!("the id {} is taken: choose another", yori_proto::id_address(id));
    for id in [3, 4, 6, 7] {
        assert_eq!(edit(pin(id, "/src/new")).unwrap_err(), taken(id));
    }
    assert_eq!(edit(pin(8, "/src/web")).unwrap_err(), "/src/web is pinned already");
    assert_eq!(edit(PinEdit::Group { pin: 1, onto: 2, group: 6 }).unwrap_err(), taken(6));
    assert!(edit(pin(8, "/src/new")).is_ok(), "anything else is taken");
}

/// What a daemon writes after removing a pinned item never has what the
/// item had before, even when an item with its id comes again: what the
/// file held is what the last write wrote.
#[tokio::test]
async fn a_pin_removed_and_pinned_again_comes_back_with_nothing_of_before() {
    let home = home_with(&body(&[], &[folder(1, 0, "/src/api", &text(20, "a later label"), &[])], &[]));
    let d = super::golden::started(home.path()).await;
    let edit = |edit: PinEdit| {
        d.sessions.lock().unwrap().edit_pins(&edit, "laptop").unwrap();
        d.save_structure_now();
    };
    edit(PinEdit::Unpin { item: 1 });
    edit(PinEdit::Pin { pin: 1, path: "/src/api".into(), before: None });
    let written = std::fs::read(file(home.path())).unwrap();
    assert_eq!(written[4..], body(&[], &[folder(1, 0, "/src/api", &[], &[])], &[]), "no label");
    let super::super::Loaded::Read(read) = load(home.path()).unwrap() else { panic!("not read") };
    let api = Pinned::Pin(Pin { id: 1, path: "/src/api".into() });
    assert_eq!(
        read.file,
        StructureFile { pins: body::FilePins { shown: vec![api], ..Default::default() }, ..Default::default() }
    );
    d.stop_writing();
}
