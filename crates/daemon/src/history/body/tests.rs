//! A history file's header and entries: every kind of entry written and
//! read back as itself, what a later release wrote kept, what Yori can't
//! hold kept unseen, and the features a header requires.

use super::*;
use wire::history_entry::happened::{self, What};
use yori_golden::{samples_of_variant, variant_names};
use yori_proto::keeping::NeedsFeatures;
use yori_proto::{Fingerprint, Happened, Person};

/// Every sample of every kind of entry.
fn every_entry() -> Vec<HistoryEntry> {
    let kinds = 0..variant_names::<Happened>().len();
    let happened = kinds.flat_map(samples_of_variant::<Happened>);
    (1..).zip(happened).map(|(number, what)| HistoryEntry { number, at: 1_765_000_000_000 + number, what }).collect()
}

/// `bytes` read, as an entry read without refusal requiring nothing.
fn read_plainly(bytes: &[u8]) -> Entry {
    let read = read_entry(bytes).unwrap();
    assert_eq!((&read.required, &read.refused), (&BTreeSet::new(), &None), "{read:?}");
    read.entry
}

#[test]
fn every_kind_of_entry_is_read_back_as_written() {
    for entry in every_entry() {
        assert_eq!(read_plainly(&write_entry(&entry).bytes), Entry::Understood(entry));
    }
}

#[test]
fn no_entry_requires_a_feature_this_release_does_not_know() {
    for entry in every_entry() {
        let written = write_entry(&entry);
        // This release knows no feature of a history file.
        assert!(written.required.is_empty(), "{:?} requires {:?}", entry.what, written.required);
    }
}

/// An entry a later release wrote whose `what` is a case this release
/// doesn't know (field 99 of `Happened`): number 5, at 6.
const LATER_CASE: &[u8] = &[0x08, 5, 0x10, 6, 0x1a, 3, 0x98, 0x06, 0x01];

#[test]
fn an_entry_of_a_kind_this_release_does_not_know_is_placed_by_its_number_and_time_alone() {
    assert_eq!(read_plainly(LATER_CASE), Entry::NotUnderstood { number: 5, at: 6 });
}

#[test]
fn an_entry_with_a_field_this_release_does_not_know_is_read_beside_it() {
    let entry = every_entry().remove(0);
    let mut bytes = write_entry(&entry).bytes;
    // Field 9 of the entry, a varint.
    bytes.extend([0x48, 0x07]);
    assert_eq!(read_plainly(&bytes), Entry::Understood(entry));
}

#[test]
fn an_entry_whose_folder_isnt_utf8_is_one_this_build_doesnt_understand() {
    let started = happened::TerminalStarted { folder: Some(b"/home/kai/caf\xe9".to_vec()), ..Default::default() };
    let what = Some(wire::history_entry::Happened { what: Some(What::TerminalStarted(started)) });
    let read = read_entry(&wire::HistoryEntry { number: 7, at: 8, what }.encode_to_vec()).unwrap();
    assert_eq!((read.entry, read.refused), (Entry::NotUnderstood { number: 7, at: 8 }, None));
}

#[test]
fn an_entry_saying_what_yori_cannot_hold_is_placed_by_its_number_and_time_saying_why() {
    let mut short_fingerprint = to_wire::entry(&left(Some(Fingerprint([3; 8]))));
    if let Some(What::Left(left)) = short_fingerprint.what.as_mut().and_then(|h| h.what.as_mut()) {
        left.who.as_mut().unwrap().fingerprint = Some(vec![3; 7]);
    }
    let joined = happened::Joined { who: Some(wire::history_entry::Person::default()), ..Default::default() };
    let no_role = wire::HistoryEntry {
        number: 3,
        at: 4,
        what: Some(wire::history_entry::Happened { what: Some(What::Joined(joined)) }),
    };
    let nothing = wire::HistoryEntry { number: 5, at: 6, what: None };
    let refusals = [
        (short_fingerprint, (1, 2), "a fingerprint of 7 bytes"),
        (no_role, (3, 4), "a role numbered 0"),
        (nothing, (5, 6), "says nothing"),
    ];
    for (entry, (number, at), why) in refusals {
        let read = read_entry(&entry.encode_to_vec()).unwrap();
        assert_eq!(read.entry, Entry::NotUnderstood { number, at }, "{why}");
        assert!(read.refused.as_deref().is_some_and(|said| said.contains(why)), "{why}: {:?}", read.refused);
    }
}

#[test]
fn only_bytes_that_do_not_decode_are_refused() {
    // Field 3, the entry's `what`, claiming more bytes than follow.
    let cut_short = [0x08, 1, 0x1a, 9, 0x00];
    assert!(matches!(read_entry(&cut_short), Err(NotRead::Malformed(_))));
}

#[test]
fn a_header_is_read_as_its_sessions_name_and_rewritten_with_what_a_later_release_added() {
    let none = BTreeSet::new();
    let mut later = new_header("api", &none);
    // Field 3 of the header, a string this release doesn't know.
    later.extend([0x1a, 2, b'h', b'i']);
    let (name, kept) = read_header(&later).unwrap();
    assert_eq!(name, "api");
    assert_eq!(rewrite_header(&kept, "api", &none), later);
}

#[test]
fn a_header_requires_the_features_it_is_written_with_and_says_so_when_read() {
    let inbox = BTreeSet::from(["inbox".to_string()]);
    let header = new_header("api", &inbox);
    assert_eq!(&header[..7], b"\x0a\x05inbox", "field 1, before anything else");
    let refused = read_header(&header).unwrap_err();
    assert_eq!(refused, NotRead::NeedsFeatures(NeedsFeatures { lacking: vec!["inbox".to_string()] }));
    let (_, kept) = read_header(&new_header("api", &BTreeSet::new())).unwrap();
    assert!(kept.required().is_empty());
    assert_eq!(rewrite_header(&kept, "api", &inbox), header, "widened when rewritten");
}

#[test]
fn a_header_requiring_a_feature_this_release_lacks_is_refused_before_anything_else() {
    let mut later = vec![0x0a, 5];
    later.extend(b"inbox");
    later.extend(new_header("api", &BTreeSet::new()));
    let lacking = vec!["inbox".to_string()];
    assert_eq!(read_header(&later).unwrap_err(), NotRead::NeedsFeatures(NeedsFeatures { lacking }));
}

fn left(fingerprint: Option<Fingerprint>) -> HistoryEntry {
    let who = Person { name: "kai".into(), fingerprint, you: false, this_device: false };
    HistoryEntry { number: 1, at: 2, what: Happened::Left { who } }
}
