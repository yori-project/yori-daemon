//! The structure documents' trees, edits and limits, as the docs promise them.

use super::*;

fn pane(id: u64, terminal: u64) -> Part {
    Part::Pane { id, terminal }
}

fn split(id: u64, axis: Axis) -> Part {
    Part::Split { id, axis, ratio: RATIO_EVEN }
}

#[test]
fn a_tab_travels_flat_and_is_one_tree() {
    let parts = vec![split(1, Axis::Right), pane(2, 20), split(3, Axis::Down), pane(4, 40), pane(5, 50)];
    let root = tree(&parts).unwrap();
    assert_eq!(root.depth(), 2);
    assert_eq!(root.parts(), parts);
    assert!(tree(&parts[..4]).unwrap_err().contains("missing a part"));
    let mut more = parts.clone();
    more.push(pane(6, 60));
    assert!(tree(&more).unwrap_err().contains("left over"));
    assert!(tree(&[]).is_err());
}

#[test]
fn splits_nest_at_most_eight_deep_and_a_deep_chain_is_refused_without_recursing() {
    let chain = |n: usize| {
        let mut parts: Vec<Part> = (0..n).map(|i| split(100 + i as u64, Axis::Right)).collect();
        // A chain leaning left, in preorder: every split, then its panes.
        parts.extend((0..=n).map(|i| pane(1000 + i as u64, 2000 + i as u64)));
        parts
    };
    assert_eq!(tree(&chain(8)).unwrap().depth(), 8);
    assert!(tree(&chain(9)).unwrap_err().contains("8 deep"));
    // A million splits in a row: refused at the ninth.
    let deep: Vec<Part> = (0..1_000_000).map(|i| split(i + 1, Axis::Down)).collect();
    assert!(tree(&deep).unwrap_err().contains("8 deep"));
}

#[test]
fn a_structure_is_checked_whole() {
    let tab = |id, parts| Tab { id, parts };
    let good = vec![tab(1, vec![split(2, Axis::Right), pane(3, 30), pane(4, 40)]), tab(5, vec![pane(6, 60)])];
    check_structure(&good).unwrap();
    let twice = vec![tab(1, vec![pane(2, 30)]), tab(3, vec![pane(2, 40)])];
    assert!(check_structure(&twice).unwrap_err().contains("used twice"));
    let shown_twice = vec![tab(1, vec![pane(2, 30)]), tab(3, vec![pane(4, 30)])];
    assert!(check_structure(&shown_twice).unwrap_err().contains("two panes"));
    let zero = vec![tab(0, vec![pane(2, 30)])];
    assert!(check_structure(&zero).is_err());
    let bad_ratio =
        vec![tab(1, vec![Part::Split { id: 2, axis: Axis::Down, ratio: RATIO_WHOLE }, pane(3, 1), pane(4, 2)])];
    assert!(check_structure(&bad_ratio).unwrap_err().contains("ratio"));
    let many: Vec<Tab> = (0..65).map(|i| tab(1 + i * 2, vec![pane(2 + i * 2, 1000 + i)])).collect();
    assert!(check_structure(&many).unwrap_err().contains("64 tabs"));
    check_structure(&many[..64]).unwrap();
}

#[test]
fn a_tab_has_at_most_sixteen_panes() {
    // A balanced tree: 16 panes in 15 splits, 4 deep.
    fn balanced(n: usize, next: &mut u64) -> Vec<Part> {
        *next += 1;
        if n == 1 {
            return vec![pane(*next, *next + 10_000)];
        }
        let mut parts = vec![split(*next, Axis::Right)];
        parts.extend(balanced(n / 2, next));
        parts.extend(balanced(n - n / 2, next));
        parts
    }
    let mut next = 1;
    check_structure(&[Tab { id: 1, parts: balanced(16, &mut next) }]).unwrap();
    let mut next = 1;
    assert!(check_structure(&[Tab { id: 1, parts: balanced(17, &mut next) }]).unwrap_err().contains("16 panes"));
}

#[test]
fn pins_are_checked_whole() {
    let pin = |id, path: &str| Pin { id, path: path.into() };
    let good = vec![
        Pinned::Pin(pin(1, "/src/api")),
        Pinned::Group { id: 2, name: "Client work".into(), pins: vec![pin(3, "/src/a"), pin(4, "/src/b")] },
    ];
    check_pins(&good).unwrap();
    let alone = vec![Pinned::Group { id: 2, name: "x".into(), pins: vec![pin(3, "/a")] }];
    assert!(check_pins(&alone).unwrap_err().contains("two pins"));
    assert!(check_pins(&[Pinned::Pin(pin(1, "/a")), Pinned::Pin(pin(2, "/a"))]).unwrap_err().contains("pinned"));
    assert!(check_pins(&[Pinned::Pin(pin(1, "relative"))]).is_err());
    assert!(check_group_name("a\u{7}b").is_err());
    assert!(check_group_name(&"x".repeat(65)).is_err());
    check_group_name(&"é".repeat(64)).unwrap();
    let many: Vec<Pinned> = (1..=257).map(|i| Pinned::Pin(pin(i, &format!("/p/{i}")))).collect();
    assert!(check_pins(&many).unwrap_err().contains("256 pins"));
}

#[test]
fn every_id_in_a_document_is_not_0_and_used_once() {
    let tab = |id, parts| Tab { id, parts };
    let used_twice = |r: Result<(), String>| r.unwrap_err().contains("used twice");
    assert!(used_twice(check_structure(&[tab(1, vec![pane(1, 30)])])));
    assert!(used_twice(check_structure(&[tab(1, vec![split(2, Axis::Right), pane(2, 30), pane(3, 40)])])));
    assert!(used_twice(check_structure(&[tab(1, vec![pane(0, 30)])])));
    let pin = |id, path: &str| Pin { id, path: path.into() };
    let group = |id, pins| Pinned::Group { id, name: "g".into(), pins };
    assert!(used_twice(check_pins(&[Pinned::Pin(pin(1, "/a")), group(1, vec![pin(2, "/b"), pin(3, "/c")])])));
    assert!(used_twice(check_pins(&[group(1, vec![pin(1, "/b"), pin(3, "/c")])])));
    assert!(used_twice(check_pins(&[group(2, vec![pin(3, "/b"), pin(3, "/c")])])));
    assert!(used_twice(check_pins(&[Pinned::Pin(pin(0, "/a"))])));
    assert!(used_twice(check_pins(&[group(0, vec![pin(2, "/b"), pin(3, "/c")])])));
}

#[test]
fn the_pins_stop_at_256_kib_encoded() {
    // Paths of 4000 bytes (under MAX_PATH), about 4004 encoded: 65
    // fit in 256 KiB, 66 don't. No folder need exist, so this holds on
    // systems whose paths stop sooner (macOS, at 1024 bytes).
    let path = |i: u64| format!("/{i:03}{}", "p".repeat(3996));
    let pins = |n: u64| (1..=n).map(|i| Pinned::Pin(Pin { id: i, path: path(i) })).collect::<Vec<_>>();
    check_pins(&pins(65)).unwrap();
    let why = check_pins(&pins(66)).unwrap_err();
    assert!(why.contains(&format!("more than the {MAX_PINS_SIZE} kept")), "{why}");
}
