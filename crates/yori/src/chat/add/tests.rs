use super::*;
use crate::chat::named::{Among, named_one};
use yori_client::Fingerprint;

const KAI: DeviceKey = [3; 32];
const DESK: DeviceKey = [4; 32];
const DESK_TOO: DeviceKey = [5; 32];

fn name_of(device: &DeviceKey) -> DeviceName {
    let (name, hex) = match *device {
        KAI => ("kai", "4f2c91d077aba91e"),
        DESK => ("desk", "4f2c91d0ffff0000"),
        _ => ("desk", "77aa00001234abcd"),
    };
    DeviceName { name: Some(name.into()), fingerprint: Fingerprint::parse(hex).unwrap(), you: false }
}

#[test]
fn a_waiting_device_is_named_by_its_name_or_eight_digits_or_more_of_its_fingerprint() {
    let waiting = [KAI, DESK];
    assert_eq!(named_one(&waiting, "kai", &name_of, Among::Waiting), Ok(KAI));
    assert_eq!(named_one(&waiting, "4f2c 91d0 ff", &name_of, Among::Waiting), Ok(DESK));
    let shared = named_one(&waiting, "4f2c91d0", &name_of, Among::Waiting).unwrap_err();
    assert!(shared.contains("names several devices waiting: kai 4f2c…a91e, desk 4f2c…0000"), "{shared}");
    let none = named_one(&waiting, "lin", &name_of, Among::Waiting).unwrap_err();
    assert!(none.contains("waiting are kai 4f2c…a91e, desk 4f2c…0000"), "{none}");
    assert_eq!(named_one(&[], "kai", &name_of, Among::Waiting), Err("no device waits to be let in".into()));
}

#[test]
fn two_waiting_devices_of_one_name_are_told_apart_by_their_fingerprints() {
    let waiting = [DESK, DESK_TOO];
    let both = named_one(&waiting, "desk", &name_of, Among::Waiting).unwrap_err();
    assert!(both.contains("give more of a fingerprint"), "{both}");
    assert_eq!(named_one(&waiting, "77aa0000", &name_of, Among::Waiting), Ok(DESK_TOO));
}

#[test]
fn a_device_is_shown_whole_before_anyone_says_yes() {
    assert_eq!(whole(&name_of(&KAI)), "kai (4f2c 91d0 77ab a91e)");
}

#[test]
fn a_device_held_back_is_refused_saying_when_it_can_be_let_in_again() {
    let held = [HeldBack { device: KAI, remaining: 5 * 60 * 1000 }];
    let said = held_back_one(&held, "kai", &name_of, "pair").expect("refused");
    let from = words::from_now(5 * 60 * 1000);
    assert_eq!(
        said,
        format!("kai (4f2c 91d0 77ab a91e) can be let in again from {from}: it said it couldn't follow pair's chat")
    );
    assert_eq!(held_back_one(&held, "desk", &name_of, "pair"), None, "a device not held back");
}
