//! A map's values: matched by their key, and a value this release can't
//! understand (a message's or an enum's) kept whole, as the bytes read.

use prost::Message;
use yori_proto::keeping::{ItemKey, NotUnderstood};

use super::lists::stamps_drawer;
use super::{later, later_desk, read, read_back, rewritten, this};

#[test]
fn a_spare_is_matched_by_its_key_and_one_this_release_cannot_understand_is_kept() {
    let mut written = later_desk(vec![]);
    written.spares.insert("odd".into(), stamps_drawer(5, "odd"));
    let (desk, _) = read(&written);
    assert!(!desk.spares.contains_key("odd"), "left out of the value");
    let after = read_back(&rewritten(&written, |desk| {
        desk.spares.get_mut("left").unwrap().label = "relabelled".into();
        desk.spares.insert("right".into(), this::Drawer { id: 6, ..Default::default() });
    }));
    assert_eq!(after.spares["odd"], written.spares["odd"]);
    assert_eq!((after.spares["left"].label.as_str(), after.spares["left"].depth), ("relabelled", 90));
    assert_eq!(after.spares["right"].depth, 0);
}

#[test]
fn a_finish_this_release_cannot_understand_in_a_map_is_kept_and_replaced_by_one_written_at_its_key() {
    let legs = [("front".to_string(), later::Finish::Oak as i32), ("back".to_string(), later::Finish::Steel as i32)];
    let written = later::Desk { legs: legs.into(), ..later_desk(vec![]) };
    let (mut desk, kept) = read(&written);
    assert_eq!(desk.legs.keys().collect::<Vec<_>>(), ["front"]);
    let unchanged = kept.write(&desk).unwrap();
    assert_eq!((read_back(&unchanged.bytes).legs, unchanged.replaced), (written.legs, vec![]));
    desk.legs.insert("back".into(), this::Finish::Oak as i32);
    let rewritten = kept.write(&desk).unwrap();
    let back =
        NotUnderstood { list: "yori.files.m1.Desk.legs".into(), key: ItemKey::Text("back".into()), inside: vec![] };
    assert_eq!(rewritten.replaced, [back]);
    let oak = later::Finish::Oak as i32;
    assert_eq!(read_back(&rewritten.bytes).legs, [("front".to_string(), oak), ("back".to_string(), oak)].into());
}

#[test]
fn a_content_whose_oneof_this_release_cannot_tell_in_a_map_is_kept_as_read() {
    let stamps = later::Content { content: Some(later::content::Content::Stamps("airmail".into())) };
    let written = later::Desk { contents: [("odd".to_string(), stamps)].into(), ..later_desk(vec![]) };
    let (desk, kept) = read(&written);
    assert!(desk.contents.is_empty());
    assert_eq!(kept.write(&desk).unwrap().bytes, written.encode_to_vec());
}
