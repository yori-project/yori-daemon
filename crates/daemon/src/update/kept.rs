//! What `update.json` keeps of a record another release wrote: keys this
//! release doesn't know, at the top and in an end it knows, and an end it
//! can't read, written back as they were; and this release's records held
//! to golden bytes (`golden/0.1.2/update/`): each written as its golden
//! file (`release_writes_*`, which goes once the writer stops being
//! 0.1.2's), and each golden file read to its record, which lasts as long
//! as the record's keys do (`reads_*_of_0_1_2`).

use super::{Ended, RECORD, Record, ended, last, read, write};
use crate::worktrees::scratch::Scratch;
use serde_json::{Value, json};
use yori_golden::GoldenFolder;
use yori_proto::UpdateEnd;
use yori_proto::keeping::{OrUnknown, OtherKeys};

/// This release's golden files.
fn golden() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.2"))
}

/// The keys of `value`, an object, as a struct keeps those it doesn't know.
fn other(value: Value) -> OtherKeys {
    serde_json::from_value(value).unwrap()
}

/// Records a later release wrote, by their golden file's name: one whose
/// end this release reads, with keys it doesn't know at the top and in
/// the end, and one whose end it can't read.
fn later_records() -> [(&'static str, Record); 2] {
    let record = |ended| Record {
        asked: Some("0.1.3".into()),
        started: 1_764_000_000,
        pid: 4242,
        ended: Some(ended),
        other: other(json!({ "channel": "beta" })),
    };
    let updated = Ended::Updated { version: "0.1.3+a1b2c3d".into(), other: other(json!({ "took": 12.5 })) };
    let rolled_back = json!({ "RolledBack": { "to": "0.1.2" } });
    [
        ("update/kept-end.json", record(OrUnknown::Known(updated))),
        ("update/unknown-end.json", record(OrUnknown::Unknown(rolled_back))),
    ]
}

#[test]
fn release_writes_update_json_with_what_it_keeps() {
    for (name, record) in later_records() {
        let home = Scratch::new();
        write(home.path(), &record).unwrap();
        golden().check(name, &std::fs::read(home.path().join(RECORD)).unwrap());
    }
}

#[test]
fn reads_update_json_of_0_1_2() {
    for (name, record) in later_records() {
        let home = Scratch::new();
        std::fs::write(home.path().join(RECORD), golden().read(name)).unwrap();
        assert_eq!(read(home.path()), Some(record), "{name}: read otherwise");
    }
}

#[test]
fn a_record_read_and_written_again_keeps_what_this_release_cannot_read() {
    let written = json!({
        "asked": null,
        "started": 1,
        "pid": 2,
        "ended": { "Failed": { "why": "no such release", "code": 7, "said": { "lang": "en" } } },
        "channel": "beta",
        "ratio": 1.0715660391465826e-75
    });
    let home = Scratch::new();
    std::fs::write(home.path().join(RECORD), written.to_string()).unwrap();
    write(home.path(), &read(home.path()).unwrap()).unwrap();
    let again: Value = serde_json::from_slice(&std::fs::read(home.path().join(RECORD)).unwrap()).unwrap();
    assert_eq!(again, written);
}

#[test]
fn an_end_this_release_cannot_read_is_kept_and_reads_as_no_record() {
    let (_, record) = later_records().into_iter().nth(1).unwrap();
    let home = Scratch::new();
    write(home.path(), &record).unwrap();
    assert_eq!(last(home.path()), None, "nothing it can tell");
    // The updater's last word replaces the end, keeping the record's keys.
    let end = UpdateEnd::Failed { why: "no such release".into() };
    ended(&home.path().join(RECORD), end.clone()).unwrap();
    let now = read(home.path()).unwrap();
    assert_eq!((now.ended, now.other), (Some(OrUnknown::Known(end.into())), record.other));
}

#[test]
fn a_record_that_cannot_be_read_is_no_record() {
    let home = Scratch::new();
    for text in ["{", r#"{"started": "soon"}"#, "[]"] {
        std::fs::write(home.path().join(RECORD), text).unwrap();
        assert_eq!((read(home.path()), last(home.path())), (None, None), "{text}");
    }
}
