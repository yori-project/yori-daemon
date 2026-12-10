//! A keyed list's items: matched by their key, and an item this release
//! can't understand kept whole, as the bytes read, in its place.

use prost::Message;
use yori_proto::keeping::{ItemKey, NotRead, NotUnderstood, NotWritten};

use super::{desk_body, labels, later, later_desk, later_drawer, read, read_back, rewritten, this};

/// A drawer holding something this release doesn't know: stamps.
pub(super) fn stamps_drawer(id: u64, label: &str) -> later::Drawer {
    let stamps = later::content::Content::Stamps("first class".into());
    later::Drawer { content: Some(later::Content { content: Some(stamps) }), ..later_drawer(id, label) }
}

/// A drawer of a finish this release doesn't know: steel.
fn steel_drawer(id: u64, label: &str) -> later::Drawer {
    later::Drawer { finish: later::Finish::Steel as i32, ..later_drawer(id, label) }
}

/// A drawer coated in a finish this release doesn't know, among others.
fn coated_drawer(id: u64, label: &str) -> later::Drawer {
    later::Drawer { coats: vec![later::Finish::Oak as i32, later::Finish::Steel as i32], ..later_drawer(id, label) }
}

#[test]
fn each_drawer_keeps_what_this_release_does_not_know_wherever_it_moves() {
    let written = later_desk(vec![later_drawer(1, "pens"), later_drawer(2, "papers"), later_drawer(3, "clips")]);
    let after = read_back(&rewritten(&written, |desk| {
        desk.drawers.reverse();
        desk.drawers.retain(|drawer| drawer.id != 2);
        desk.drawers.push(this::Drawer { id: 4, label: "new".into(), ..Default::default() });
    }));
    let depths: Vec<(u64, u32)> = after.drawers.iter().map(|drawer| (drawer.id, drawer.depth)).collect();
    assert_eq!(depths, [(3, 30), (1, 10), (4, 0)], "matched by id; the one removed gone; the new one with none");
}

#[test]
fn a_drawer_this_release_cannot_understand_is_left_out_of_its_value_listed_and_written_back_as_read() {
    let drawers =
        vec![later_drawer(1, "pens"), stamps_drawer(2, "stamps"), steel_drawer(3, "steel"), coated_drawer(4, "coats")];
    let written = later_desk(drawers);
    let (desk, kept) = read(&written);
    assert_eq!(desk.drawers.iter().map(|drawer| drawer.id).collect::<Vec<_>>(), [1]);
    let listed: Vec<ItemKey> = kept.not_understood().into_iter().map(|item| item.key).collect();
    assert_eq!(listed, [ItemKey::Unsigned(2), ItemKey::Unsigned(3), ItemKey::Unsigned(4)]);
    let after = rewritten(&written, |desk| desk.drawers[0].label = "changed".into());
    let mut expected = written;
    expected.drawers[0].label = "changed".into();
    assert_eq!(after, expected.encode_to_vec());
}

#[test]
fn a_drawer_kept_whole_keeps_its_place() {
    let (a, c) = (|| later_drawer(1, "a"), || later_drawer(3, "c"));
    let placed = |drawers: Vec<later::Drawer>, change: fn(&mut this::Desk)| -> Vec<String> {
        let after = read_back(&rewritten(&later_desk(drawers), change));
        labels(&after).into_iter().map(str::to_string).collect()
    };
    let reverse: fn(&mut this::Desk) = |desk| desk.drawers.reverse();
    let only_c: fn(&mut this::Desk) = |desk| desk.drawers.retain(|drawer| drawer.id == 3);
    assert_eq!(placed(vec![a(), stamps_drawer(2, "x"), c()], reverse), ["c", "a", "x"], "after the one it followed");
    assert_eq!(placed(vec![a(), stamps_drawer(2, "x"), c()], only_c), ["x", "c"], "none earlier still there");
    assert_eq!(placed(vec![stamps_drawer(2, "x"), a(), c()], reverse), ["x", "c", "a"], "first when read");
    let two_kept = vec![a(), stamps_drawer(2, "x"), steel_drawer(4, "y"), c()];
    assert_eq!(placed(two_kept, only_c), ["x", "y", "c"], "the nearest earlier one still there");
}

#[test]
fn a_list_holding_two_items_with_one_key_is_refused_as_malformed() {
    for twice in [vec![later_drawer(1, "x"), stamps_drawer(1, "y")], vec![later_drawer(1, "a"), later_drawer(1, "b")]] {
        let refused = desk_body().read(&later_desk(twice).encode_to_vec()).unwrap_err();
        assert!(matches!(&refused, NotRead::Malformed(why) if why.contains("two items with key 1")), "{refused:?}");
    }
}

#[test]
fn an_item_written_at_a_kept_item_s_key_replaces_it_and_says_so() {
    let written = later_desk(vec![later_drawer(1, "pens"), stamps_drawer(2, "stamps")]);
    let (mut desk, kept) = read(&written);
    desk.drawers.push(this::Drawer { id: 2, label: "new".into(), ..Default::default() });
    let rewritten = kept.write(&desk).unwrap();
    let stamps = NotUnderstood { list: "yori.files.m1.Desk.drawers".into(), key: ItemKey::Unsigned(2), inside: vec![] };
    assert_eq!(rewritten.replaced, [stamps], "the newest wins, said");
    assert_eq!(labels(&read_back(&rewritten.bytes)), ["pens", "new"], "the stamps drawer is gone, once");
}

#[test]
fn a_tray_written_at_a_kept_tray_s_key_replaces_it_inside_its_drawer() {
    let steel = later::Tray { name: "pins".into(), finish: later::Finish::Steel as i32, slots: 3 };
    let written = later_desk(vec![later::Drawer { trays: vec![steel], ..later_drawer(1, "pens") }]);
    let (mut desk, kept) = read(&written);
    desk.drawers[0].trays.push(this::Tray { name: "pins".into(), finish: this::Finish::Oak as i32 });
    let rewritten = kept.write(&desk).unwrap();
    let pins = NotUnderstood {
        list: "yori.files.m1.Drawer.trays".into(),
        key: ItemKey::Text("pins".into()),
        inside: vec![ItemKey::Unsigned(1)],
    };
    assert_eq!(rewritten.replaced, [pins]);
    let trays = read_back(&rewritten.bytes).drawers.remove(0).trays;
    let oak = later::Tray { name: "pins".into(), finish: later::Finish::Oak as i32, slots: 0 };
    assert_eq!(trays, [oak]);
}

#[test]
fn a_write_holding_two_items_at_one_key_is_refused() {
    let written = later_desk(vec![later_drawer(1, "pens"), stamps_drawer(2, "stamps")]);
    let (mut desk, kept) = read(&written);
    desk.drawers.push(this::Drawer { id: 5, ..Default::default() });
    desk.drawers.push(this::Drawer { id: 5, ..Default::default() });
    let refused = kept.write(&desk).unwrap_err();
    assert_eq!(refused, NotWritten::SameKey { list: "yori.files.m1.Desk.drawers".into(), key: ItemKey::Unsigned(5) });
}

#[test]
fn a_tray_this_release_cannot_understand_leaves_its_drawer_understood() {
    let steel = later::Tray { name: "pins".into(), finish: later::Finish::Steel as i32, slots: 3 };
    let plain = later::Tray { name: "clips".into(), slots: 2, ..Default::default() };
    let drawer = later::Drawer { trays: vec![steel.clone(), plain.clone()], ..later_drawer(1, "pens") };
    let written = later_desk(vec![drawer]);
    let (_, kept) = read(&written);
    let listed = kept.not_understood();
    let pins = NotUnderstood {
        list: "yori.files.m1.Drawer.trays".into(),
        key: ItemKey::Text("pins".into()),
        inside: vec![ItemKey::Unsigned(1)],
    };
    assert_eq!(listed, [pins]);
    let after = rewritten(&written, |desk| desk.drawers[0].label = "relabelled".into());
    let mut expected = written.clone();
    expected.drawers[0].label = "relabelled".into();
    assert_eq!(after, expected.encode_to_vec(), "the drawer changed, the tray it understands keeping its slots");
    let after = read_back(&rewritten(&written, |desk| desk.drawers[0].trays.clear()));
    assert_eq!(after.drawers[0].trays, [steel], "the tray it can't understand kept; the other removed");
}

#[test]
fn a_drawer_this_release_reads_but_cannot_hold_is_kept_whole_once_it_says_so() {
    let written = later_desk(vec![later_drawer(1, "pens"), later_drawer(2, "papers"), later_drawer(3, "clips")]);
    let (mut desk, mut kept) = read(&written);
    // Drawer 2 decodes, but its kind finds a value in it it can't hold.
    assert!(kept.keep_whole("drawers", &ItemKey::Unsigned(2)));
    assert!(!kept.keep_whole("drawers", &ItemKey::Unsigned(7)), "no such drawer");
    assert!(!kept.keep_whole("no_such_list", &ItemKey::Unsigned(2)), "no such list");
    let listed: Vec<ItemKey> = kept.not_understood().into_iter().map(|item| item.key).collect();
    assert_eq!(listed, [ItemKey::Unsigned(2)]);
    desk.drawers.retain(|drawer| drawer.id != 2);
    desk.drawers[0].label = "changed".into();
    let after = kept.write(&desk).unwrap().bytes;
    let mut expected = written;
    expected.drawers[0].label = "changed".into();
    assert_eq!(after, expected.encode_to_vec(), "drawer 2 written back as read, in its place");
}
