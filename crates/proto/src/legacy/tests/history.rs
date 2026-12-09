//! History entries as a history file keeps them: format 2's, in the
//! protocol's shape at version 39, and format 1's older shape, which
//! 0.1.1 reads as version 36's.

use super::{golden, release_agrees};
use crate::legacy::{self, PROTOCOL_VERSION, history_format_1};
use crate::shape::with_peer;
use yori_golden::{debug, legacy_holds, samples_of_variant, variant_names};

/// The client protocol version whose shape history format 1's entries
/// are in: the last before a terminal's start said its conversation.
const FORMAT_1_SHAPE: u32 = 36;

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

/// 0.1.1 reads a format 1 entry into its own entry, whose terminal start
/// has a conversation and folder (none, read from format 1) that legacy's
/// format 1 entry lacks: shown without them.
#[test]
fn release_agrees_on_every_format_1_entry() {
    let golden = golden();
    let shown = |entry: &crate::HistoryEntry| debug(entry).replace(", conversation: None, folder: None", "");
    for (number, name) in variant_names::<history_format_1::Happened>().iter().enumerate() {
        with_peer(FORMAT_1_SHAPE, || {
            let legacy = entries(samples_of_variant(number), format_1_entry);
            let release = entries(samples_of_variant(number), release_entry);
            yori_golden::release_agrees(&golden, &format_1_file(name), (&legacy, &release), shown);
        });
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
