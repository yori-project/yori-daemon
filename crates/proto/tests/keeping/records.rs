//! Records: read when this release understands them, else kept as the
//! bytes read, to be copied.

use prost::Message;
use std::collections::BTreeSet;

use yori_proto::keeping::{FileRecord, Record};

use super::{DESCRIPTORS, later, this};

fn notes() -> FileRecord<this::Note> {
    FileRecord::new(DESCRIPTORS).unwrap()
}

#[test]
fn a_record_this_release_understands_is_read_beside_fields_it_does_not_know() {
    let papers = later::Content { content: Some(later::content::Content::Papers("minutes".into())) };
    let note = later::Note { content: Some(papers), text: "met".into(), page: 4 };
    let read = notes().read(&note.encode_to_vec()).unwrap();
    let papers = this::Content { content: Some(this::content::Content::Papers("minutes".into())) };
    assert_eq!(read, Record::Understood(this::Note { content: Some(papers), text: "met".into() }));
}

#[test]
fn a_record_whose_oneof_this_release_cannot_tell_is_kept_as_the_bytes_read() {
    let stamps = later::Content { content: Some(later::content::Content::Stamps("airmail".into())) };
    let bytes = later::Note { content: Some(stamps), text: "posted".into(), page: 2 }.encode_to_vec();
    assert_eq!(notes().read(&bytes).unwrap(), Record::NotUnderstood(bytes));
}

#[test]
fn only_a_message_marked_a_record_is_read_as_one() {
    let error = FileRecord::<this::Desk>::new(DESCRIPTORS).unwrap_err();
    assert!(format!("{error:#}").contains("(yori.record)"), "{error:#}");
}

#[test]
fn a_record_written_says_the_features_its_cases_require() {
    let pens = this::Content { content: Some(this::content::Content::Pens(3)) };
    let note = this::Note { content: Some(pens), text: "stocked".into() };
    let written = notes().write(&note);
    assert_eq!(written.required, BTreeSet::from(["pens".to_string()]));
    assert_eq!(written.bytes, note.encode_to_vec());

    let papers = this::Content { content: Some(this::content::Content::Papers("minutes".into())) };
    let plain = notes().write(&this::Note { content: Some(papers), text: "met".into() });
    assert!(plain.required.is_empty(), "{:?}", plain.required);
}

#[test]
fn a_record_s_bytes_say_the_features_it_requires_as_its_writer_did() {
    let pens = later::Content { content: Some(later::content::Content::Pens(3)) };
    let later_note = later::Note { content: Some(pens), text: "stocked".into(), page: 9 }.encode_to_vec();
    assert_eq!(notes().required(&later_note).unwrap(), BTreeSet::from(["pens".to_string()]));
    let papers = this::Content { content: Some(this::content::Content::Papers("minutes".into())) };
    let plain = notes().write(&this::Note { content: Some(papers), text: "met".into() });
    assert_eq!(notes().required(&plain.bytes).unwrap(), plain.required);
}
