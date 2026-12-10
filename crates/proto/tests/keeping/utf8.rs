//! A `bytes` field marked `(yori.text)`: an item holding a value of it
//! that isn't UTF-8 is one this release can't understand, kept whole as
//! read, wherever in the item the value is; and only a marked field is
//! read as UTF-8 text.

use prost::Message;

use super::{desk_body, this};

/// Bytes that aren't UTF-8: a Latin-1 name.
const NOT_UTF8: &[u8] = b"caf\xe9";

/// Drawer `id`, its paths and its place's path UTF-8.
fn drawer(id: u64) -> this::Drawer {
    let place = Some(this::Place { path: b"/b".to_vec() });
    this::Drawer { id, paths: vec![b"/a".to_vec()], place, ..Default::default() }
}

/// A change made to a drawer.
type Change = fn(&mut this::Drawer);

#[test]
fn a_drawer_holding_a_marked_value_that_isnt_utf8_is_kept_whole_wherever_the_value_is() {
    let cases: [(&str, Change); 2] = [
        ("one of its repeated paths", |drawer| drawer.paths.push(NOT_UTF8.to_vec())),
        ("its place's path, a message down", |drawer| drawer.place = Some(this::Place { path: NOT_UTF8.to_vec() })),
    ];
    for (where_, change) in cases {
        let mut odd = drawer(2);
        change(&mut odd);
        let in_list = this::Desk { drawers: vec![drawer(1), odd.clone()], ..Default::default() };
        let in_map =
            this::Desk { spares: [("odd".into(), odd), ("fine".into(), drawer(3))].into(), ..Default::default() };
        for (held, written) in [("a list's item", in_list), ("a map's value", in_map)] {
            let bytes = written.encode_to_vec();
            let (desk, kept) = desk_body().read(&bytes).unwrap();
            assert_eq!(desk.drawers.len() + desk.spares.len(), 1, "{where_}, in {held}: only the good one read");
            assert_eq!(kept.not_understood().len(), 1, "{where_}, in {held}");
            assert_eq!(kept.write(&desk).unwrap().bytes, bytes, "{where_}, in {held}: written back as read");
        }
    }
}

#[test]
fn a_marked_field_is_read_as_its_utf8_text() {
    assert_eq!(desk_body().utf8_of::<this::Place>("path", b"/b".to_vec()), "/b");
}

#[test]
#[should_panic(expected = "yori.files.m1.Drawer.label isn't marked (yori.text)")]
fn a_field_not_marked_read_as_utf8_text_panics_whatever_its_value() {
    desk_body().utf8_of::<this::Drawer>("label", b"top".to_vec());
}
