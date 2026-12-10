//! A chat's files a later release of their file major wrote: what this
//! release doesn't understand (fields it doesn't know, at any depth, and
//! a list's item of a kind it doesn't know) is written back by each
//! rewrite, and a file needing a feature it lacks leaves the chat alone,
//! never written.

use super::room::{Device, Machine, ROOMY, SESSION};
use crate::wire::yori::files::m1 as wire;
use bytes::Bytes;
use prost::Message as _;
use std::collections::BTreeMap;
use std::path::Path;
use yori_proto::chat::MAX_KEY_PACKAGE;
use yori_proto::{CannotFollow, ChatPost, ChatRefusal, FileLeftAlone, LeftAlone, WhyWaits};

/// A field no release of the major has yet: number 99, the varint 7.
const UNKNOWN: [u8; 3] = [0x98, 0x06, 0x07];

/// A device a later release keeps a report of.
const LATER: [u8; 32] = [0xcc; 32];

/// The length of a file's magic and file major.
const HEADER: usize = 12;

#[test]
fn what_a_later_release_wrote_is_written_back_by_each_rewrite() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::opening(&machine, SESSION);
    let mut ben = Device::new(&machine, false);
    ana.let_in(&machine, SESSION, &mut ben);
    let folder = machine.folder(SESSION);
    rewrite(&folder.join("hot"), hot_written_later);
    let cold = cold_named(&machine);
    rewrite(&folder.join(&cold), cold_written_later);

    let machine = machine.restarted(ROOMY);
    let logged = machine.logged.lock().unwrap().join("\n");
    assert!(
        logged.contains("holds 1 item a later release wrote, which this release doesn't understand: kept as they are"),
        "{logged}"
    );
    // A post writes the hot file; key packages given, a new cold file.
    ana.say(&machine, SESSION, "after the later release");
    let cy = [0x0c; 32];
    machine.give_role(cy, false);
    let packages = vec![Bytes::from(vec![7; MAX_KEY_PACKAGE])];
    machine.relays.give_key_packages(SESSION, cy, packages).unwrap().unwrap();
    assert_ne!(cold_named(&machine), cold, "a new generation");

    let hot = body_of(&folder.join("hot"));
    let unknowns = hot.windows(UNKNOWN.len()).filter(|window| *window == UNKNOWN).count();
    assert_eq!(unknowns, 3, "the hot file's own field, and each follower's");
    let cold = body_of(&folder.join(cold_named(&machine)));
    assert!(cold.windows(UNKNOWN.len()).any(|window| window == UNKNOWN), "the cold file's own field");
    let reported = wire::ChatRelayCold::decode(cold.as_slice()).unwrap().unfollowable.unwrap().reported;
    assert!(reported.iter().any(|report| report.device == LATER && report.why == 99), "{reported:?}");
}

/// Ben's report of a kind this release doesn't know, kept whole, until
/// Ben reports now: replaced by this release's report at his key, and the
/// log says so.
#[test]
fn a_report_kept_whole_is_replaced_by_one_this_release_makes_at_its_device_and_said() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::opening(&machine, SESSION);
    let mut ben = Device::new(&machine, false);
    ana.let_in(&machine, SESSION, &mut ben);
    let folder = machine.folder(SESSION);
    rewrite(&folder.join(cold_named(&machine)), |body| reported_later(body, &ben.key));

    let machine = machine.restarted(ROOMY);
    machine.report(&ben.key, machine.epoch(SESSION), CannotFollow::Missed).unwrap();
    let logged = machine.logged.lock().unwrap().join("\n");
    let said = format!(
        "yori: the chat of session #{SESSION:016x}: the item at key 32 bytes in \
         yori.files.m1.ChatRelayCold.Unfollowable.reported, kept whole from a later release, is replaced by this \
         release's own"
    );
    assert!(logged.contains(&said), "{logged}");
    let cold = body_of(&folder.join(cold_named(&machine)));
    let reported = wire::ChatRelayCold::decode(cold.as_slice()).unwrap().unfollowable.unwrap().reported;
    let whys: Vec<i32> = reported.iter().filter(|report| report.device == ben.key).map(|report| report.why).collect();
    assert!(whys.len() == 1 && whys[0] != 99, "{reported:?}");
}

/// Cy's key packages, with a field a later release wrote inside their
/// entry: carried while the entry is, and never by one made again once
/// this release let it go.
#[test]
fn a_list_item_let_go_of_and_made_again_carries_nothing_a_later_release_wrote_in_it() {
    let machine = Machine::new(ROOMY);
    Device::opening(&machine, SESSION);
    let (cy, dee) = ([0x0c; 32], [0x0d; 32]);
    let packages = || vec![Bytes::from(vec![7; MAX_KEY_PACKAGE])];
    machine.give_role(cy, false);
    machine.relays.give_key_packages(SESSION, cy, packages()).unwrap().unwrap();
    let folder = machine.folder(SESSION);
    rewrite(&folder.join(cold_named(&machine)), |body| key_packages_written_later(body, &cy));

    let machine = machine.restarted(ROOMY);
    machine.give_role(dee, false);
    machine.relays.give_key_packages(SESSION, dee, packages()).unwrap().unwrap();
    let carries = |machine: &Machine| contains(&body_of(&folder.join(cold_named(machine))), MARKED);
    assert!(carries(&machine), "carried while Cy's entry is");
    machine.take_role(&cy);
    machine.relays.tend();
    assert!(!carries(&machine), "let go of with Cy's entry");
    machine.give_role(cy, false);
    machine.relays.give_key_packages(SESSION, cy, packages()).unwrap().unwrap();
    assert!(!carries(&machine), "back with an entry made again");
}

#[test]
fn a_chat_whose_file_needs_a_feature_this_release_lacks_is_left_alone_and_never_written() {
    let machine = Machine::new(ROOMY);
    let ana = Device::opening(&machine, 1);
    let mut cy = Device::opening(&machine, 2);
    let mut dee = Device::new(&machine, false);
    cy.let_in(&machine, 2, &mut dee);
    let held = cy.say(&machine, 2, "held for dee");
    let hot = machine.folder(1).join("hot");
    rewrite(&hot, needing_a_later_feature);
    let item = machine.folder(2).join(format!("{held:016x}.item"));
    rewrite(&item, needing_a_later_feature);
    let kept = [every_file(&machine, 1), every_file(&machine, 2)];

    let machine = machine.restarted(ROOMY);
    let logged = machine.logged.lock().unwrap().join("\n");
    assert!(logged.contains("needs features this release lacks: later"), "{logged}");
    // Each named for the daemon's status, by its kind.
    let lacks = |kind: &str| FileLeftAlone { kind: kind.into(), why: LeftAlone::Lacks(vec!["later".into()]) };
    assert_eq!(machine.relays.left_alone(), [lacks("chat-relay-hot"), lacks("chat-relay-item")]);
    for (session, device) in [(1, &ana), (2, &cy)] {
        let refused = machine.relays.post(session, &device.key, ChatPost::ToChat(Bytes::new())).unwrap();
        assert_eq!(refused, Err(ChatRefusal::Waits { why: WhyWaits::NewerBuild }));
        let state = device.chat.as_ref().unwrap().public_state().unwrap();
        let reopened = machine.relays.open(session, device.key, &state).unwrap();
        assert_eq!(reopened, Err(ChatRefusal::Waits { why: WhyWaits::NewerBuild }), "never opened anew over it");
    }
    machine.relays.tend();
    assert_eq!([every_file(&machine, 1), every_file(&machine, 2)], kept, "never written");
}

/// Each file of `session`'s chat, by name, and its bytes.
fn every_file(machine: &Machine, session: u64) -> BTreeMap<String, Vec<u8>> {
    let read = |name: String| (std::fs::read(machine.folder(session).join(&name)).unwrap(), name);
    machine.files(session).into_iter().map(read).map(|(bytes, name)| (name, bytes)).collect()
}

/// The name of the cold file `SESSION`'s chat keeps.
fn cold_named(machine: &Machine) -> String {
    machine.files(SESSION).into_iter().find(|name| name.starts_with("cold-")).expect("a cold file")
}

fn body_of(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()[HEADER..].to_vec()
}

/// The file at `path` with its body as `change` makes it, its header kept.
fn rewrite(path: &Path, change: impl FnOnce(&[u8]) -> Vec<u8>) {
    let bytes = std::fs::read(path).unwrap();
    let body = change(&bytes[HEADER..]);
    std::fs::write(path, [&bytes[..HEADER], &body].concat()).unwrap();
}

/// A hot file's body with a field this release doesn't know, in itself and
/// in each follower.
fn hot_written_later(body: &[u8]) -> Vec<u8> {
    let mut hot = wire::ChatRelayHot::decode(body).unwrap();
    let followers = std::mem::take(&mut hot.followers);
    let mut later = hot.encode_to_vec();
    for follower in followers {
        later.extend(field(5, &[follower.encode_to_vec(), UNKNOWN.to_vec()].concat()));
    }
    later.extend(UNKNOWN);
    later
}

/// A cold file's body with a field this release doesn't know, and a
/// report of a kind it doesn't know.
fn cold_written_later(body: &[u8]) -> Vec<u8> {
    let mut cold = wire::ChatRelayCold::decode(body).unwrap();
    let later = wire::chat_relay_cold::unfollowable::Report { device: LATER.to_vec(), why: 99, epoch: 1 };
    cold.unfollowable.as_mut().unwrap().reported.push(later);
    [cold.encode_to_vec(), UNKNOWN.to_vec()].concat()
}

/// A cold file's body holding a report by `device` of a kind this release
/// doesn't know.
fn reported_later(body: &[u8], device: &[u8; 32]) -> Vec<u8> {
    let mut cold = wire::ChatRelayCold::decode(body).unwrap();
    let later = wire::chat_relay_cold::unfollowable::Report { device: device.to_vec(), why: 99, epoch: 1 };
    cold.unfollowable.as_mut().unwrap().reported.push(later);
    cold.encode_to_vec()
}

/// A field no release of the major has yet, length-delimited so it is
/// found by its bytes alone: number 99.
const MARKED: &[u8] = b"a later release's field";

/// A cold file's body with a field this release doesn't know inside the
/// key packages `device` gave.
fn key_packages_written_later(body: &[u8], device: &[u8; 32]) -> Vec<u8> {
    let mut cold = wire::ChatRelayCold::decode(body).unwrap();
    let (given, others): (Vec<_>, Vec<_>) =
        std::mem::take(&mut cold.key_packages).into_iter().partition(|given| given.device == device);
    cold.key_packages = others;
    let mut later = cold.encode_to_vec();
    for entry in given {
        later.extend(field(5, &[entry.encode_to_vec(), field(99, MARKED)].concat()));
    }
    later
}

fn contains(bytes: &[u8], wanted: &[u8]) -> bool {
    bytes.windows(wanted.len()).any(|window| window == wanted)
}

/// A body that requires the feature `later`: field 1, first.
fn needing_a_later_feature(body: &[u8]) -> Vec<u8> {
    [field(1, b"later"), body.to_vec()].concat()
}

/// Field `number`, length-delimited, holding `bytes`.
fn field(number: u32, bytes: &[u8]) -> Vec<u8> {
    let mut encoded = Vec::new();
    prost::encoding::encode_key(number, prost::encoding::WireType::LengthDelimited, &mut encoded);
    prost::encoding::encode_varint(bytes.len() as u64, &mut encoded);
    encoded.extend(bytes);
    encoded
}
