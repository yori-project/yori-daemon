//! What released builds drop of `trust.json`, put back, against golden
//! writes. `before.json` is the store as this build wrote it: two devices and a
//! member who reach it through its relay, a machine added by its `y1:` address,
//! one paired at an address with its relay off and what it told, an invite for
//! anywhere. The released build v0.4.33 (`yori-linux-x86_64` from
//! yori-releases, SHA-256
//! a98efd3714da0a7a23e8d61b1e756fdee8e3f786a7ea1c51bdd477897991abb3 in that
//! release's SHA256SUMS), run on it in a scratch home with the member's session
//! live there, then wrote `v0.4.33-removed.json` after `yori trust rm desk
//! --yes`, and `v0.4.33-readded.json` after `yori trust add --device <desk's
//! key> --name desk` (desk again, a new entry).

use super::super::*;
use crate::fs::tests::Scratch;

const BEFORE: &str = include_str!("before.json");
const REMOVED: &str = include_str!("v0.4.33-removed.json");
const READDED: &str = include_str!("v0.4.33-readded.json");

/// A home whose `trust.json` is `written`, beside what this build kept
/// aside when it wrote `BEFORE`.
fn home(written: &str) -> Scratch {
    let home = Scratch::new("aside");
    std::fs::write(trust_file(&home.0), written).unwrap();
    std::fs::write(aside::aside_file(&home.0), aside::of(BEFORE.as_bytes()).unwrap()).unwrap();
    home
}

fn read(home: &Scratch) -> Trust {
    match load(&home.0) {
        TrustLoad::Read(trust) => trust,
        other => panic!("{other:?}"),
    }
}

fn device<'a>(trust: &'a Trust, name: &str) -> Option<&'a Device> {
    trust.devices.iter().find(|device| device.name == name)
}

fn machine<'a>(trust: &'a Trust, name: &str) -> &'a Machine {
    trust.machines.iter().find(|machine| machine.name == name).unwrap()
}

#[test]
fn what_a_released_build_dropped_is_put_back_to_the_entries_still_there() {
    let trust = read(&home(REMOVED));
    assert!(device(&trust, "laptop").unwrap().through_relay, "laptop reaches it through its relay");
    assert!(device(&trust, "desk").is_none(), "removed by the released build, and removed still");
    assert!(trust.members[0].through_relay, "kai reaches it through its relay");
    let studio = machine(&trust, "studio");
    assert_eq!(
        studio.known_relay().map(|relay| (relay.at.to_string(), relay.on)),
        Some(("relay.example.org".into(), true))
    );
    assert!(studio.reached_only_through_relay(), "added by its y1: address");
    let lab = machine(&trust, "lab");
    assert_eq!(lab.known_relay().map(|relay| relay.on), Some(false));
    assert_eq!(lab.told, ["192.0.2.7:4710"]);
    assert!(trust.invites[0].anywhere, "an invite for anywhere");
    assert!(trust.notes.iter().any(|note| note.contains("put back")), "{:?}", trust.notes);
}

#[test]
fn an_entry_a_released_build_made_again_is_given_nothing_its_old_one_had() {
    let trust = read(&home(READDED));
    let desk = device(&trust, "desk").expect("added again");
    assert_eq!(
        (desk.added.known(), desk.through_relay),
        (Some(&Added::Ssh), false),
        "another entry: trust is never widened"
    );
    assert!(device(&trust, "laptop").unwrap().through_relay);
}

#[test]
fn a_store_this_build_wrote_is_read_as_it_is_whatever_the_side_file_says() {
    let Decoded::Trust(mut trust) = Trust::decode(BEFORE.as_bytes()).unwrap() else { panic!("left alone") };
    let laptop = device(&trust, "laptop").unwrap().key;
    trust.reach_through_relay(&laptop, false).unwrap();
    let home = home(std::str::from_utf8(&trust.encode().unwrap()).unwrap());
    assert!(!device(&read(&home), "laptop").unwrap().through_relay, "turned off since, as the store says");
    // And each write of the store writes the side file again.
    save(&home.0, &trust).unwrap();
    let kept = std::fs::read_to_string(aside::aside_file(&home.0)).unwrap();
    assert_eq!(kept.matches("through_relay").count(), 2, "desk's and kai's, no longer laptop's: {kept}");
}

#[test]
fn a_side_file_that_cant_be_read_costs_the_store_nothing() {
    let home = home(REMOVED);
    std::fs::write(aside::aside_file(&home.0), "not json").unwrap();
    let trust = read(&home);
    assert_eq!(trust.devices.len(), 1);
    assert!(!trust.devices[0].through_relay, "nothing put back");
    assert!(trust.notes.iter().any(|note| note.contains("can't be read")), "{:?}", trust.notes);
}
