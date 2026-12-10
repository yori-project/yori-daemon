//! The structure documents' edits, refusals, bounds and file: every edit and
//! every refusal, concurrent edits ordered, a property that any order of edits
//! leaves a valid structure, and the file's cases (newer, damaged, missing).

use super::*;
use anyhow::Result;
use body::{FilePins, KeptPins, KeptTabs, SessionTabs, StructureFile};
use std::path::PathBuf;
use yori_proto::structure::{
    MAX_DEPTH, MAX_GROUPS, MAX_PANES, MAX_PINS, MAX_TABS, RATIO_EVEN, RATIO_WHOLE, check_structure,
};
use yori_proto::{Arrange, Axis, Part, Pin, PinEdit, Pinned, Tab};

/// A session `api` whose listed terminals are 1 to 99 (`api/1`…).
fn api(on: &str) -> impl Fn(&[Tab], &mut Gone, &Arrange) -> Result<Vec<Tab>> + '_ {
    move |tabs, gone, edit| {
        let terminal = api_terminal;
        arrange(tabs, gone, edit, &Editing { session: "api", terminal: &terminal, on, kept: &KeptTabs::default() })
    }
}

/// The address of `api`'s listed terminal `id`, if it is one of 1 to 99.
fn api_terminal(id: u64) -> Option<String> {
    (1..100).contains(&id).then(|| format!("api/{id}"))
}

/// A scratch home with its `state/`, whose structure file holds `body` at
/// this release's file major.
fn home_with(body: &[u8]) -> crate::worktrees::scratch::Scratch {
    let home = crate::worktrees::scratch::Scratch::new();
    crate::state::make_dir(home.path()).unwrap();
    std::fs::write(file(home.path()), [FORMAT.to_be_bytes().as_slice(), body].concat()).unwrap();
    home
}

fn pane(id: u64, terminal: u64) -> Part {
    Part::Pane { id, terminal }
}

/// One tab (100) with one pane (101) showing api/1.
fn one_tab() -> Vec<Tab> {
    vec![Tab { id: 100, parts: vec![pane(101, 1)] }]
}

fn split(pane: u64, axis: Axis, new: u64, terminal: u64) -> Arrange {
    Arrange::Split { pane, axis, split: new + 1000, new, terminal }
}

#[test]
fn a_session_with_no_tabs_is_given_its_first_and_only_once() {
    let edit = api("laptop");
    let mut gone = Gone::default();
    let begin = Arrange::Begin { tabs: one_tab() };
    let tabs = edit(&[], &mut gone, &begin).unwrap();
    assert_eq!(tabs, one_tab());
    let again = Arrange::Begin { tabs: vec![Tab { id: 200, parts: vec![pane(201, 2)] }] };
    assert!(edit(&tabs, &mut gone, &again).unwrap_err().to_string().contains("has its tabs already"));
    assert!(edit(&[], &mut gone, &Arrange::Begin { tabs: vec![] }).unwrap_err().to_string().contains("no tabs"));
    // Only its own terminals.
    let foreign = Arrange::Begin { tabs: vec![Tab { id: 1, parts: vec![pane(2, 500)] }] };
    let refused = edit(&[], &mut gone, &foreign).unwrap_err().to_string();
    assert!(refused.contains("no terminal #00000000000001f4 in api"), "{refused}");
}

#[test]
fn every_edit_does_what_it_says() {
    let edit = api("laptop");
    let mut gone = Gone::default();
    let mut tabs = one_tab();
    // api/1 | api/2, then api/2 above api/3.
    tabs = edit(&tabs, &mut gone, &split(101, Axis::Right, 102, 2)).unwrap();
    tabs = edit(&tabs, &mut gone, &split(102, Axis::Down, 103, 3)).unwrap();
    assert_eq!(
        tabs[0].parts,
        vec![
            Part::Split { id: 1102, axis: Axis::Right, ratio: RATIO_EVEN },
            pane(101, 1),
            Part::Split { id: 1103, axis: Axis::Down, ratio: RATIO_EVEN },
            pane(102, 2),
            pane(103, 3),
        ]
    );
    // A second tab before the first, then moved to the end.
    tabs = edit(&tabs, &mut gone, &Arrange::AddTab { tab: 200, pane: 201, terminal: 4, before: Some(100) }).unwrap();
    assert_eq!(tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [200, 100]);
    tabs = edit(&tabs, &mut gone, &Arrange::MoveTab { tab: 200, before: None }).unwrap();
    assert_eq!(tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [100, 200]);
    tabs = edit(&tabs, &mut gone, &Arrange::MoveTab { tab: 200, before: Some(100) }).unwrap();
    assert_eq!(tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [200, 100]);
    // A ratio, and another terminal shown in a pane.
    tabs = edit(&tabs, &mut gone, &Arrange::SetRatio { split: 1102, ratio: 2500 }).unwrap();
    assert!(tabs[1].parts.contains(&Part::Split { id: 1102, axis: Axis::Right, ratio: 2500 }));
    tabs = edit(&tabs, &mut gone, &Arrange::Show { pane: 201, terminal: 5 }).unwrap();
    assert_eq!(tabs[0].parts, [pane(201, 5)]);
    // Closing a pane: its sibling takes the split's place.
    tabs = edit(&tabs, &mut gone, &Arrange::ClosePane { pane: 102 }).unwrap();
    assert_eq!(
        tabs[1].parts,
        vec![Part::Split { id: 1102, axis: Axis::Right, ratio: 2500 }, pane(101, 1), pane(103, 3)]
    );
    // Closing a tab's last pane closes it; closing a tab closes its panes.
    tabs = edit(&tabs, &mut gone, &Arrange::ClosePane { pane: 201 }).unwrap();
    assert_eq!(tabs.len(), 1);
    tabs = edit(&tabs, &mut gone, &Arrange::CloseTab { tab: 100 }).unwrap();
    assert!(tabs.is_empty());
}

#[test]
fn an_edit_that_no_longer_fits_is_refused_saying_what_happened_and_changes_nothing() {
    let (on_desktop, on_laptop) = (api("desktop"), api("laptop"));
    let mut gone = Gone::default();
    let tabs = on_laptop(&one_tab(), &mut gone, &split(101, Axis::Right, 102, 2)).unwrap();
    let tabs = on_laptop(&tabs, &mut gone, &split(102, Axis::Down, 103, 3)).unwrap();
    // The desktop closes a pane; the laptop, not told yet, splits it.
    let closed = on_desktop(&tabs, &mut gone, &Arrange::ClosePane { pane: 103 }).unwrap();
    let refused = on_laptop(&closed, &mut gone, &split(103, Axis::Down, 104, 4)).unwrap_err().to_string();
    assert_eq!(refused, "that pane was closed on desktop");
    // The split that held it was undone with it.
    let refused = on_laptop(&closed, &mut gone, &Arrange::SetRatio { split: 1103, ratio: 1 }).unwrap_err();
    assert_eq!(refused.to_string(), "that split was undone when a pane in it was closed on desktop");
    let shut = on_desktop(&closed, &mut gone, &Arrange::CloseTab { tab: 100 }).unwrap();
    for (edit, says) in [
        (Arrange::MoveTab { tab: 100, before: None }, "that tab was closed on desktop"),
        (Arrange::ClosePane { pane: 101 }, "that pane was closed with its tab on desktop"),
        (Arrange::AddTab { tab: 7, pane: 8, terminal: 9, before: Some(100) }, "that tab was closed on desktop"),
    ] {
        assert_eq!(on_laptop(&shut, &mut gone, &edit).unwrap_err().to_string(), says);
    }
    // An id never seen is said as one.
    let refused = on_laptop(&closed, &mut gone, &Arrange::ClosePane { pane: 0xabc }).unwrap_err();
    assert_eq!(refused.to_string(), "there is no pane #0000000000000abc in api");
    // A refused edit leaves what it was given as it was, and notes nothing.
    let mut quiet = Gone::default();
    let over = Arrange::SetRatio { split: 1102, ratio: RATIO_WHOLE };
    assert!(on_laptop(&closed, &mut quiet, &over).is_err());
    assert!(quiet.recent.is_empty());
}

#[test]
fn two_splits_of_one_pane_at_once_are_both_kept_one_after_the_other() {
    let (on_desktop, on_laptop) = (api("desktop"), api("laptop"));
    let mut gone = Gone::default();
    // Both named pane 101, which both saw; the daemon takes them in turn.
    let first = on_laptop(&one_tab(), &mut gone, &split(101, Axis::Down, 102, 2)).unwrap();
    let both = on_desktop(&first, &mut gone, &split(101, Axis::Right, 103, 3)).unwrap();
    let shown: Vec<u64> = both[0]
        .parts
        .iter()
        .filter_map(|p| if let Part::Pane { terminal, .. } = p { Some(*terminal) } else { None })
        .collect();
    assert_eq!(shown, [1, 3, 2]);
}

#[test]
fn ids_terminals_and_ratios_are_checked() {
    let edit = api("laptop");
    let mut gone = Gone::default();
    let tabs = one_tab();
    // An id the document has, or 0, is taken.
    for taken in [100, 101, 0] {
        let e = Arrange::AddTab { tab: taken, pane: 7, terminal: 2, before: None };
        assert!(edit(&tabs, &mut gone, &e).unwrap_err().to_string().contains("is taken"), "{taken}");
    }
    let same = Arrange::Split { pane: 101, axis: Axis::Down, split: 7, new: 7, terminal: 2 };
    assert!(edit(&tabs, &mut gone, &same).unwrap_err().to_string().contains("is taken"));
    // A terminal shows in one pane at most.
    let twice = split(101, Axis::Down, 102, 1);
    assert_eq!(edit(&tabs, &mut gone, &twice).unwrap_err().to_string(), "api/1 is in a pane already");
    let tabs = edit(&tabs, &mut gone, &split(101, Axis::Down, 102, 2)).unwrap();
    let show = Arrange::Show { pane: 102, terminal: 1 };
    assert_eq!(edit(&tabs, &mut gone, &show).unwrap_err().to_string(), "api/1 is in a pane already");
    // Showing what it shows changes nothing.
    assert_eq!(edit(&tabs, &mut gone, &Arrange::Show { pane: 102, terminal: 2 }).unwrap(), tabs);
    // A terminal of another session (or none) is refused as one it doesn't have.
    let other = Arrange::Show { pane: 102, terminal: 500 };
    assert!(edit(&tabs, &mut gone, &other).unwrap_err().to_string().contains("no terminal"));
    for ratio in [0, RATIO_WHOLE] {
        assert!(edit(&tabs, &mut gone, &Arrange::SetRatio { split: 1102, ratio }).is_err());
    }
}

#[test]
fn an_edit_past_a_bound_is_refused_saying_which() {
    let edit = api("laptop");
    let mut gone = Gone::default();
    // 64 tabs, then one more.
    let many: Vec<Tab> =
        (0..MAX_TABS as u64).map(|i| Tab { id: 3000 + i, parts: vec![pane(4000 + i, 1 + i)] }).collect();
    let more = Arrange::AddTab { tab: 9000, pane: 9001, terminal: 99, before: None };
    assert!(edit(&many, &mut gone, &more).unwrap_err().to_string().contains("at most 64 tabs"));
    // 16 panes in a tab, 8 deep at most: a chain of splits down one side
    // reaches 8 deep first; a balanced tab reaches 16 panes.
    let mut chain = one_tab();
    let mut last = 101;
    for i in 0..MAX_DEPTH as u64 {
        chain = edit(&chain, &mut gone, &split(last, Axis::Down, 200 + i, 2 + i)).unwrap();
        last = 200 + i;
    }
    let deeper = edit(&chain, &mut gone, &split(last, Axis::Down, 300, 50)).unwrap_err().to_string();
    assert!(deeper.contains("8 deep"), "{deeper}");
    let mut wide = one_tab();
    let mut panes = vec![101u64];
    let mut next = 500u64;
    while panes.len() < MAX_PANES {
        // Split each pane in turn: a balanced tree, 4 deep at 16 panes.
        let target = panes.remove(0);
        next += 1;
        wide = edit(&wide, &mut gone, &split(target, Axis::Right, next, next - 480)).unwrap();
        panes.push(target);
        panes.push(next);
    }
    let over = edit(&wide, &mut gone, &split(panes[0], Axis::Down, 999, 90)).unwrap_err().to_string();
    assert!(over.contains("at most 16 panes"), "{over}");
}

/// A small, seeded generator: the property test needs no dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*.
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

/// Some id from `tabs`, or a made-up one now and then.
fn some_id(rng: &mut Rng, tabs: &[Tab], panes: bool) -> u64 {
    let all: Vec<u64> = tabs
        .iter()
        .flat_map(|t| &t.parts)
        .filter_map(|p| match (*p, panes) {
            (Part::Pane { id, .. }, true) | (Part::Split { id, .. }, false) => Some(id),
            _ => None,
        })
        .collect();
    if all.is_empty() || rng.below(8) == 0 { 1 + rng.below(5000) } else { all[rng.below(all.len() as u64) as usize] }
}

#[test]
fn any_order_of_edits_leaves_a_valid_structure_and_a_refused_one_changes_nothing() {
    let edit = api("laptop");
    for seed in 1..=300u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut gone = Gone::default();
        let mut tabs: Vec<Tab> = Vec::new();
        for _ in 0..120 {
            let tab_ids: Vec<u64> = tabs.iter().map(|t| t.id).collect();
            let some_tab = |rng: &mut Rng| {
                if tab_ids.is_empty() || rng.below(8) == 0 {
                    1 + rng.below(5000)
                } else {
                    tab_ids[rng.below(tab_ids.len() as u64) as usize]
                }
            };
            let fresh = 10_000 + rng.below(1 << 40);
            let terminal = 1 + rng.below(99);
            let e = match rng.below(9) {
                0 => Arrange::Begin { tabs: vec![Tab { id: fresh, parts: vec![pane(fresh + 1, terminal)] }] },
                1 => Arrange::AddTab {
                    tab: fresh,
                    pane: fresh + 1,
                    terminal,
                    before: if rng.below(2) == 0 { None } else { Some(some_tab(&mut rng)) },
                },
                2 => Arrange::CloseTab { tab: some_tab(&mut rng) },
                3 => Arrange::MoveTab { tab: some_tab(&mut rng), before: Some(some_tab(&mut rng)) },
                4 | 5 => Arrange::Split {
                    pane: some_id(&mut rng, &tabs, true),
                    axis: if rng.below(2) == 0 { Axis::Right } else { Axis::Down },
                    split: fresh,
                    new: fresh + 1,
                    terminal,
                },
                6 => Arrange::ClosePane { pane: some_id(&mut rng, &tabs, true) },
                7 => Arrange::SetRatio {
                    split: some_id(&mut rng, &tabs, false),
                    ratio: rng.below(u64::from(RATIO_WHOLE) + 1) as u16,
                },
                _ => Arrange::Show { pane: some_id(&mut rng, &tabs, true), terminal },
            };
            let before = tabs.clone();
            match edit(&tabs, &mut gone, &e) {
                Ok(after) => {
                    check_structure(&after).unwrap_or_else(|why| panic!("seed {seed}: {e:?} left {after:?}: {why}"));
                    tabs = after;
                }
                Err(_) => assert_eq!(tabs, before, "seed {seed}: a refused {e:?} changed something"),
            }
        }
    }
}

#[test]
fn a_pane_whose_terminal_is_removed_leaves_its_tab() {
    let edit = api("laptop");
    let mut gone = Gone::default();
    let tabs = edit(&one_tab(), &mut gone, &split(101, Axis::Right, 102, 2)).unwrap();
    let tabs = edit(&tabs, &mut gone, &Arrange::AddTab { tab: 200, pane: 201, terminal: 3, before: None }).unwrap();
    assert_eq!(prune(&tabs, |_| true, &mut gone, |_| String::new()), None, "nothing went");
    let left = prune(&tabs, |t| t != 2 && t != 3, &mut gone, |t| format!("its terminal api/{t} was removed")).unwrap();
    assert_eq!(left, one_tab());
    let refused = edit(&left, &mut gone, &Arrange::ClosePane { pane: 102 }).unwrap_err().to_string();
    assert_eq!(refused, "that pane was closed: its terminal api/2 was removed");
    let refused = edit(&left, &mut gone, &Arrange::CloseTab { tab: 200 }).unwrap_err().to_string();
    assert_eq!(refused, "that tab was closed with its last pane: its terminal api/3 was removed");
}

#[test]
fn what_went_is_remembered_within_a_bound() {
    let mut gone = Gone::default();
    for id in 1..=(REMEMBERED as u64 + 10) {
        gone.note(id, "pane", "was closed on desktop".into());
    }
    assert_eq!(gone.recent.len(), REMEMBERED);
    assert_eq!(gone.missing("pane", 1, "api").to_string(), "there is no pane #0000000000000001 in api");
    assert_eq!(gone.missing("pane", 20, "api").to_string(), "that pane was closed on desktop");
}

fn pinned(edits: &[PinEdit]) -> Result<Vec<Pinned>> {
    let mut gone = Gone::default();
    let mut now = Vec::new();
    for e in edits {
        now = edit_pins(&now, &KeptPins::default(), &mut gone, e, "laptop")?;
    }
    Ok(now)
}

fn pin(pin: u64, path: &str) -> PinEdit {
    PinEdit::Pin { pin, path: path.into(), before: None }
}

/// The pins as `api, Group [web, docs]`, by their last path part.
fn shown(pins: &[Pinned]) -> String {
    let name = |p: &Pin| p.path.rsplit('/').next().unwrap_or_default().to_string();
    pins.iter()
        .map(|item| match item {
            Pinned::Pin(p) => name(p),
            Pinned::Group { name: n, pins, .. } => {
                format!("{n} [{}]", pins.iter().map(name).collect::<Vec<_>>().join(", "))
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[test]
fn pins_are_pinned_grouped_ungrouped_renamed_and_moved() {
    let base = [pin(1, "/src/api"), pin(2, "/src/web"), pin(3, "/src/docs")];
    assert_eq!(shown(&pinned(&base).unwrap()), "api, web, docs");
    // A pin dragged onto another: a group of the two, in the other's place.
    let grouped = [&base[..], &[PinEdit::Group { pin: 3, onto: 1, group: 10 }]].concat();
    assert_eq!(shown(&pinned(&grouped).unwrap()), "Group [api, docs], web");
    // Onto a pin in a group, or the group: it joins it.
    let joined = [&grouped[..], &[PinEdit::Group { pin: 2, onto: 3, group: 11 }]].concat();
    assert_eq!(shown(&pinned(&joined).unwrap()), "Group [api, docs, web]");
    let renamed = [&joined[..], &[PinEdit::Rename { group: 10, name: "Client work".into() }]].concat();
    assert_eq!(shown(&pinned(&renamed).unwrap()), "Client work [api, docs, web]");
    // Dragged out: back at the top; a group left with one pin is undone.
    let out =
        [&renamed[..], &[PinEdit::Ungroup { pin: 2, before: Some(10) }, PinEdit::Ungroup { pin: 3, before: None }]]
            .concat();
    assert_eq!(shown(&pinned(&out).unwrap()), "web, api, docs");
    // Moved, and unpinned.
    let moved = [&base[..], &[PinEdit::Move { item: 3, before: Some(1) }, PinEdit::Unpin { item: 2 }]].concat();
    assert_eq!(shown(&pinned(&moved).unwrap()), "docs, api");
    // Within a group.
    let within = [&joined[..], &[PinEdit::Move { item: 2, before: Some(1) }]].concat();
    assert_eq!(shown(&pinned(&within).unwrap()), "Group [web, api, docs]");
    // A group unpinned takes its pins; one pin unpinned from a pair undoes it.
    let unpinned = [&grouped[..], &[PinEdit::Unpin { item: 10 }]].concat();
    assert_eq!(shown(&pinned(&unpinned).unwrap()), "web");
    let one_left = [&grouped[..], &[PinEdit::Unpin { item: 3 }]].concat();
    assert_eq!(shown(&pinned(&one_left).unwrap()), "api, web");
    // Dragging a group's pin onto a lone pin: a new group; the old, left
    // with one, undone.
    let across = [&grouped[..], &[PinEdit::Group { pin: 3, onto: 2, group: 12 }]].concat();
    assert_eq!(shown(&pinned(&across).unwrap()), "api, Group [web, docs]");
}

#[test]
fn a_pin_edit_that_doesnt_fit_is_refused_saying_why() {
    let base = [pin(1, "/src/api"), pin(2, "/src/web")];
    let refused = |more: PinEdit| pinned(&[&base[..], &[more]].concat()).unwrap_err().to_string();
    assert_eq!(refused(pin(3, "/src/api")), "/src/api is pinned already");
    assert!(refused(pin(1, "/x")).contains("is taken"));
    assert!(refused(PinEdit::Group { pin: 1, onto: 1, group: 9 }).contains("with itself"));
    assert!(refused(PinEdit::Group { pin: 1, onto: 2, group: 2 }).contains("is taken"));
    assert!(refused(PinEdit::Ungroup { pin: 1, before: None }).contains("isn't in a group"));
    assert!(refused(PinEdit::Rename { group: 1, name: "x".into() }).contains("is a pin, not a group"));
    assert!(refused(PinEdit::Rename { group: 9, name: "x".into() }).contains("no group"));
    let grouped = [&base[..], &[PinEdit::Group { pin: 2, onto: 1, group: 9 }]].concat();
    let refused_grouped = |more: PinEdit| pinned(&[&grouped[..], &[more]].concat()).unwrap_err().to_string();
    assert!(refused_grouped(PinEdit::Rename { group: 9, name: "\u{1b}[2J".into() }).contains("control"));
    assert!(refused_grouped(PinEdit::Rename { group: 9, name: "x".repeat(65) }).contains("64 characters"));
    assert!(refused_grouped(PinEdit::Move { item: 1, before: Some(9) }).contains("within its own group"));
    // A new pin goes at the top: before a pin in a group is said so.
    let into_a_group = PinEdit::Pin { pin: 5, path: "/src/docs".into(), before: Some(2) };
    assert_eq!(
        refused_grouped(into_a_group),
        "/src/web is in group Group: this goes at the top, before a pin or a group there"
    );
    // What was unpinned is said so.
    let mut gone = Gone::default();
    let none = KeptPins::default();
    let now = edit_pins(&pinned(&base).unwrap(), &none, &mut gone, &PinEdit::Unpin { item: 2 }, "desktop").unwrap();
    let late = edit_pins(&now, &none, &mut gone, &PinEdit::Group { pin: 2, onto: 1, group: 9 }, "laptop").unwrap_err();
    assert_eq!(late.to_string(), "that pin was unpinned on desktop");
}

#[test]
fn pins_stop_at_their_bounds() {
    let many: Vec<PinEdit> = (1..=MAX_PINS as u64).map(|i| pin(i, &format!("/p/{i}"))).collect();
    let full = pinned(&many).unwrap();
    let mut gone = Gone::default();
    let over =
        edit_pins(&full, &KeptPins::default(), &mut gone, &pin(9999, "/p/more"), "laptop").unwrap_err().to_string();
    assert!(over.contains("at most 256 pins"), "{over}");
    // 64 groups of two, then one more.
    let mut edits: Vec<PinEdit> = (1..=130u64).map(|i| pin(i, &format!("/g/{i}"))).collect();
    for g in 0..MAX_GROUPS as u64 {
        edits.push(PinEdit::Group { pin: 2 * g + 2, onto: 2 * g + 1, group: 1000 + g });
    }
    let groups = pinned(&edits).unwrap();
    let group = PinEdit::Group { pin: 130, onto: 129, group: 2000 };
    let over = edit_pins(&groups, &KeptPins::default(), &mut gone, &group, "laptop");
    assert!(over.unwrap_err().to_string().contains("at most 64 groups"));
}

fn scratch() -> PathBuf {
    let mut template = *b"/tmp/yori-XXXXXX\0";
    // SAFETY: a writable NUL-terminated template that outlives the call.
    let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
    assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
    let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
    crate::state::make_dir(&home).unwrap();
    home
}

#[test]
fn the_file_keeps_every_sessions_tabs_and_the_pins_privately_and_leaves_a_newer_one_alone() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = scratch();
    assert!(matches!(load(&home).unwrap(), Loaded::None));
    let kept = StructureFile {
        sessions: vec![(7, SessionTabs { shown: one_tab(), kept: KeptTabs::default() })],
        pins: FilePins { shown: vec![Pinned::Pin(Pin { id: 1, path: "/src/api".into() })], kept: KeptPins::default() },
        dropped: Default::default(),
    };
    save(&home, &kept, None).unwrap();
    let Loaded::Read(back) = load(&home).unwrap() else { panic!("not read back") };
    assert_eq!(back.file, kept);
    assert_eq!(std::fs::metadata(file(&home)).unwrap().permissions().mode() & 0o777, 0o600);
    // A later release's: left alone.
    let mut newer = (FORMAT + 1).to_be_bytes().to_vec();
    newer.extend([1, 2, 3]);
    std::fs::write(file(&home), &newer).unwrap();
    assert!(matches!(load(&home).unwrap(), Loaded::TooNew(f) if f == FORMAT + 1));
    // A damaged one: an error (the daemon moves it aside).
    let mut damaged = FORMAT.to_be_bytes().to_vec();
    damaged.extend([0xff; 9]);
    std::fs::write(file(&home), &damaged).unwrap();
    assert!(load(&home).is_err());
    std::fs::write(file(&home), [0, 0]).unwrap();
    assert!(load(&home).unwrap_err().to_string().contains("too short"));
    // One past what is read: refused from its size.
    let big = std::fs::File::create(file(&home)).unwrap();
    big.set_len(MAX_FILE + 1).unwrap();
    assert!(load(&home).unwrap_err().to_string().contains("more than"));
    std::fs::remove_dir_all(&home).unwrap();
}

mod golden;
mod kept;
