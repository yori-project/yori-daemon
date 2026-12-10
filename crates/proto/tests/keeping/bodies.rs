//! A body as a whole: what a later release wrote outside any list, the
//! features a body requires, and a body that isn't one.

use prost::Message;
use yori_proto::keeping::{FileBody, NeedsFeatures, NotRead};

use super::{DESCRIPTORS, KNOWS, desk_body, later, later_desk, later_drawer, read, rewritten, this};

#[test]
fn a_body_rewritten_unchanged_is_the_bytes_a_later_release_wrote() {
    let written = later_desk(vec![later_drawer(1, "pens"), later_drawer(2, "papers")]);
    assert_eq!(rewritten(&written, |_| {}), written.encode_to_vec());
}

#[test]
fn what_this_release_changes_is_written_beside_the_fields_it_does_not_know() {
    let written = later_desk(vec![later_drawer(1, "pens")]);
    let after = rewritten(&written, |desk| {
        desk.name = "office".into();
        desk.lamp = Some(this::Lamp { watts: 60 });
    });
    let lamp = Some(later::Lamp { watts: 60, dimmable: true });
    let expected = later::Desk { name: "office".into(), lamp, ..written };
    assert_eq!(after, expected.encode_to_vec());
}

#[test]
fn a_message_this_release_leaves_out_goes_with_the_fields_it_does_not_know() {
    let written = later_desk(vec![]);
    let after = rewritten(&written, |desk| desk.lamp = None);
    assert_eq!(after, later::Desk { lamp: None, ..written }.encode_to_vec());
}

#[test]
fn a_message_outside_any_list_takes_this_release_s_change_whatever_its_oneof_held() {
    let ceiling = later::mount::Mount::Ceiling("beam".into());
    let steel = later::mount::Mount::Painted(later::Finish::Steel as i32);
    let wall = || Some(this::Mount { mount: Some(this::mount::Mount::Wall("north".into())) });
    for held in [ceiling, steel] {
        let written = later::Desk { mount: Some(later::Mount { mount: Some(held.clone()) }), ..later_desk(vec![]) };
        let after = rewritten(&written, |desk| desk.mount = wall());
        assert_eq!(this::Desk::decode(after.as_slice()).unwrap().mount, wall(), "{held:?}: this release's change");
    }
    let painted = later::mount::Mount::Painted(later::Finish::Steel as i32);
    let written = later::Desk { mount: Some(later::Mount { mount: Some(painted) }), ..later_desk(vec![]) };
    let after = rewritten(&written, |desk| desk.mount = wall());
    let wall = later::Mount { mount: Some(later::mount::Mount::Wall("north".into())) };
    assert_eq!(after, later::Desk { mount: Some(wall), ..written }.encode_to_vec(), "the enum's case gone");
}

#[test]
fn an_enum_number_this_release_does_not_know_outside_any_list_is_held_and_written_as_it_was() {
    let written = later::Desk {
        finish: later::Finish::Steel as i32,
        finishes: vec![later::Finish::Oak as i32, later::Finish::Steel as i32],
        ..later_desk(vec![])
    };
    let (desk, _) = read(&written);
    assert_eq!((desk.finish, desk.finishes.clone()), (3, vec![1, 3]), "held as numbers");
    assert_eq!(rewritten(&written, |_| {}), written.encode_to_vec());
    let changed = rewritten(&written, |desk| desk.finish = this::Finish::Oak as i32);
    assert_eq!(changed, later::Desk { finish: later::Finish::Oak as i32, ..written }.encode_to_vec());
}

#[test]
fn a_body_s_required_features_are_those_of_what_is_written_kept_parts_included() {
    let pens = this::Content { content: Some(this::content::Content::Pens(12)) };
    let drawer = this::Drawer { id: 1, content: Some(pens), ..Default::default() };
    let desk = this::Desk { required: vec!["made up".into()], drawers: vec![drawer], ..Default::default() };
    let new = desk_body().write_new(&desk).unwrap();
    assert_eq!(this::Desk::decode(new.as_slice()).unwrap().required, ["pens"], "worked out, not taken from the value");
    let glass_and_steel = vec![later::Finish::Glass as i32, later::Finish::Steel as i32];
    let kept = later::Drawer { coats: glass_and_steel, ..later_drawer(2, "kept") };
    let after = rewritten(&later_desk(vec![kept]), |desk| desk.drawers.clear());
    assert_eq!(later::Desk::decode(after.as_slice()).unwrap().required, ["glass"], "from the drawer kept whole");
}

#[test]
fn a_body_s_required_features_take_those_of_the_records_after_it() {
    let pens_and_glass = ["glass".to_string(), "pens".to_string()].into();
    let new = desk_body().write_new_requiring(&this::Desk::default(), &pens_and_glass).unwrap();
    assert_eq!(this::Desk::decode(new.as_slice()).unwrap().required, ["glass", "pens"]);
    let (_, kept) = desk_body().read(&new).unwrap();
    assert_eq!(kept.required(), &pens_and_glass, "what the body read said it requires");
    let glass = ["glass".to_string()].into();
    let again = kept.write_requiring(&this::Desk::default(), &glass).unwrap().bytes;
    assert_eq!(this::Desk::decode(again.as_slice()).unwrap().required, ["glass"], "worked out again, not kept");
}

#[test]
fn a_body_requiring_a_feature_this_release_lacks_is_refused_before_the_rest_is_read() {
    let needs = later::Desk { required: vec!["pens".into(), "brass".into()], ..later_desk(vec![]) };
    let mut bytes = needs.encode_to_vec();
    bytes.extend([0x22, 0x02, 0xff, 0xff]);
    let refused = desk_body().read(&bytes).unwrap_err();
    assert_eq!(refused, NotRead::NeedsFeatures(NeedsFeatures { lacking: vec!["brass".into()] }));
    assert!(refused.to_string().contains("brass"), "{refused}");
    let known = later::Desk { required: vec!["pens".into()], ..later_desk(vec![]) };
    assert!(desk_body().read(&known.encode_to_vec()).is_ok(), "the features it knows");
}

#[test]
fn a_body_that_does_not_decode_is_refused_as_malformed() {
    let cut_short = [0x12, 0x05, b'a'];
    let refused = desk_body().read(&cut_short).unwrap_err();
    assert!(matches!(refused, NotRead::Malformed(_)), "{refused:?}");
}

/// Field 0 is no field: no encoder writes it, so a body holding one, at
/// the top or in a message held singly, is refused as it is read, never
/// kept for a rewrite that can't write it.
#[test]
fn a_body_holding_a_field_no_encoder_writes_is_refused_as_malformed() {
    let field_zero = [0x02, 0x00];
    let mut at_the_top = later_desk(vec![]).encode_to_vec();
    at_the_top.extend(field_zero);
    let lamp = [later::Lamp { watts: 40, dimmable: true }.encode_to_vec(), field_zero.to_vec()].concat();
    let in_the_lamp = [vec![0x1a, lamp.len() as u8], lamp].concat();
    for body in [at_the_top, in_the_lamp] {
        let refused = desk_body().read(&body).unwrap_err();
        assert!(matches!(refused, NotRead::Malformed(_)), "{refused:?}");
    }
}

#[test]
fn only_a_file_s_top_message_whose_lists_all_have_keys_is_a_body() {
    assert_eq!(desk_body().kind(), "desk");
    for error in [
        FileBody::<this::Drawer>::new(DESCRIPTORS, KNOWS).unwrap_err(),
        FileBody::<later::Desk>::new(DESCRIPTORS, KNOWS).unwrap_err(),
    ] {
        assert!(format!("{error:#}").contains("(yori.file)"), "{error:#}");
    }
    // `(yori.key) = true` is option 50001, a varint: its tag, then 1. Set
    // to 0, no list's items have a key.
    let key_on = [0x88, 0xb5, 0x18, 0x01];
    let mut unkeyed = DESCRIPTORS.to_vec();
    let mut changed = 0;
    for at in 0..unkeyed.len() - key_on.len() {
        if unkeyed[at..at + key_on.len()] == key_on {
            unkeyed[at + 3] = 0;
            changed += 1;
        }
    }
    assert_eq!(changed, 2, "the two keys, a drawer's and a tray's");
    let error = FileBody::<this::Desk>::new(&unkeyed, KNOWS).unwrap_err();
    assert!(format!("{error:#}").contains("have no field marked (yori.key)"), "{error:#}");
}
