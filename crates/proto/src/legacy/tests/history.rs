//! History entries as a history file keeps them: format 2's, in the
//! protocol's shape at version 39, and format 1's older shape, which
//! this build reads through legacy's format 1.

use super::{golden, release_agrees};
use crate::legacy::{self, PROTOCOL_VERSION, history_format_1};
use yori_golden::{debug, legacy_holds, samples_of_variant, variant_names};

#[test]
fn legacy_holds_every_entry() {
    let golden = golden();
    for (number, name) in variant_names::<legacy::Happened>().iter().enumerate() {
        let entries = entries(samples_of_variant(number), format_2_entry);
        legacy_holds(&golden, &format_2_file(name), &entries);
    }
    assert_eq!(golden.names("history/format-2").len(), variant_names::<legacy::Happened>().len());
}

#[test]
fn legacy_holds_every_format_1_entry() {
    let golden = golden();
    for (number, name) in variant_names::<history_format_1::Happened>().iter().enumerate() {
        let entries = entries(samples_of_variant(number), format_1_entry);
        legacy_holds(&golden, &format_1_file(name), &entries);
    }
    assert_eq!(golden.names("history/format-1").len(), variant_names::<history_format_1::Happened>().len());
}

#[test]
fn release_agrees_on_every_entry() {
    for (number, name) in variant_names::<legacy::Happened>().iter().enumerate() {
        release_agrees(&format_2_file(name), PROTOCOL_VERSION, || {
            let legacy = entries(samples_of_variant(number), format_2_entry);
            (legacy, entries(samples_of_variant(number), release_entry))
        });
    }
}

/// A format 1 entry is read through legacy's format 1 (this build's own
/// entry has no shape of version 36 left), and becomes this build's own
/// entry with every value it held, its terminal start with no
/// conversation or folder, which format 1 lacks. Read-only: the bytes
/// are legacy's (`legacy_holds_every_format_1_entry`).
#[test]
fn every_format_1_entry_reads_as_this_builds_own_without_a_conversation() {
    let shown = |entry: &crate::HistoryEntry| debug(entry).replace(", conversation: None, folder: None", "");
    for number in 0..variant_names::<history_format_1::Happened>().len() {
        let legacy = entries(samples_of_variant(number), format_1_entry);
        let own: Vec<String> = legacy.iter().map(|e| shown(&crate::HistoryEntry::from(e.clone()))).collect();
        assert_eq!(own, legacy.iter().map(debug).collect::<Vec<_>>(), "variant {number}");
    }
}

/// The numbers every sample entry has: its number past what 32 bits
/// hold.
const NUMBER: u64 = 4_000_000_001;
const AT: u64 = 1_765_000_000_000;

/// An entry for each of `happened`, made by `entry`.
fn entries<H, E>(happened: Vec<H>, entry: impl Fn(H) -> E) -> Vec<E> {
    happened.into_iter().map(entry).collect()
}

fn format_2_entry(what: legacy::Happened) -> legacy::HistoryEntry {
    legacy::HistoryEntry { number: NUMBER, at: AT, what }
}

fn format_1_entry(what: history_format_1::Happened) -> history_format_1::HistoryEntry {
    history_format_1::HistoryEntry { number: NUMBER, at: AT, what }
}

fn release_entry(what: crate::Happened) -> crate::HistoryEntry {
    crate::HistoryEntry { number: NUMBER, at: AT, what }
}

fn format_2_file(name: &str) -> String {
    format!("history/format-2/{name}.bin")
}

fn format_1_file(name: &str) -> String {
    format!("history/format-1/{name}.bin")
}
