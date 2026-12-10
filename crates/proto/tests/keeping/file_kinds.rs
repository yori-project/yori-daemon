//! A kind of file as it lies on disk: what one file of it says of itself
//! (its file major, and the features it requires), however its major is
//! said, and what a release reads of it, as a hand-over's successor says
//! it.

use super::{desk_body, later};
use prost::Message as _;
use serde_json::json;
use std::io::Read;
use std::path::{Path, PathBuf};
use yori_proto::FileReading;
use yori_proto::keeping::{Body, FileKind, Lies, OnDisk, Step};

/// The file majors this release reads of a desk, legacy's from 5 and the
/// flow's from 16.
const OLDEST: u32 = 5;
const FIRST: u32 = 16;
const NEWEST: u32 = 17;

const MAGIC: &[u8; 8] = b"yoridesk";

fn at(home: &Path) -> std::io::Result<Vec<PathBuf>> {
    Ok(vec![home.join("desk")])
}

fn folder(home: &Path) -> PathBuf {
    home.join("desks")
}

/// Each desk's file in the desks' folder.
const DESKS: &[Step] = &[Step::Each(|name| name.ends_with(".desk"))];

fn kind(lies: Lies) -> FileKind {
    desk_body().file_kind(OLDEST..=NEWEST, FIRST, lies)
}

/// What `kind` makes of `bytes`, a file of it.
fn read(kind: &FileKind, bytes: &[u8]) -> Option<OnDisk> {
    kind.on_disk(&mut &bytes[..]).unwrap()
}

/// A desk's body that requires `required`.
fn body(required: &[&str]) -> Vec<u8> {
    let required = required.iter().map(|feature| feature.to_string()).collect();
    later::Desk { required, name: "study".into(), ..Default::default() }.encode_to_vec()
}

fn bare(major: u32, body: &[u8]) -> Vec<u8> {
    [&major.to_be_bytes()[..], body].concat()
}

fn on_disk(major: u32, required: &[&str]) -> Option<OnDisk> {
    Some(OnDisk { major, required: required.iter().map(|feature| feature.to_string()).collect() })
}

#[test]
fn a_kind_says_what_this_release_reads_of_it() {
    let reading = kind(Lies::Bare { at }).reading();
    let majors = (OLDEST..=NEWEST).collect();
    assert_eq!(reading, FileReading { kind: "desk".into(), majors, features: vec!["pens".into(), "glass".into()] });
}

#[test]
fn a_file_with_a_bare_major_says_its_major_and_what_it_requires() {
    let desk = kind(Lies::Bare { at });
    assert_eq!(read(&desk, &bare(FIRST, &body(&["pens", "inks"]))), on_disk(FIRST, &["pens", "inks"]));
    // Legacy's bodies, and a newer major's, say no features where this
    // release would look: their major alone is said.
    assert_eq!(read(&desk, &bare(OLDEST, b"legacy's own bytes")), on_disk(OLDEST, &[]));
    assert_eq!(read(&desk, &bare(NEWEST + 1, b"a later layout")), on_disk(NEWEST + 1, &[]));
    assert_eq!(read(&desk, &[0, 0]), None, "cut short");
    assert_eq!(read(&desk, &bare(FIRST, &[0xff, 0xff])), None, "not a desk's body");
}

#[test]
fn a_file_with_a_magic_says_its_major_and_what_it_requires_however_its_body_lies() {
    let whole = kind(Lies::Magic { folder, path: DESKS, magic: MAGIC, body: Body::Whole });
    let file = [&MAGIC[..], &bare(FIRST, &body(&["inks"]))].concat();
    assert_eq!(read(&whole, &file), on_disk(FIRST, &["inks"]));
    assert_eq!(read(&whole, &[&b"yorielse"[..], &bare(FIRST, &body(&[]))].concat()), None, "another kind's");

    let prefixed = kind(Lies::Magic { folder, path: DESKS, magic: MAGIC, body: Body::Prefixed });
    let header = body(&["pens"]);
    let length = u32::try_from(header.len()).unwrap().to_be_bytes();
    let file = [&MAGIC[..], &FIRST.to_be_bytes(), &length, &header, b"records after it"].concat();
    assert_eq!(read(&prefixed, &file), on_disk(FIRST, &["pens"]));
}

#[test]
fn a_text_file_says_its_major_under_its_key_and_what_it_requires() {
    let text = kind(Lies::Text { at: |home| home.join("desk.json"), key: "format" });
    let file = json!({ "format": FIRST, "required": ["lamps"], "name": "study" }).to_string();
    assert_eq!(read(&text, file.as_bytes()), on_disk(FIRST, &["lamps"]));
    let unrequired = json!({ "format": FIRST, "name": "study" }).to_string();
    assert_eq!(read(&text, unrequired.as_bytes()), on_disk(FIRST, &[]));
    assert_eq!(read(&text, b"{\"name\": \"study\"}"), None, "no major");
}

/// The bytes of a file, and a failure past them: a kind that reads only
/// what it needs never meets it.
struct Only<'a>(&'a [u8]);

impl Read for Only<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.0.is_empty() {
            return Err(std::io::Error::other("read past what it needs"));
        }
        let n = buf.len().min(self.0.len());
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

#[test]
fn a_file_is_read_only_as_far_as_what_it_says_of_itself_needs() {
    let whole = kind(Lies::Magic { folder, path: DESKS, magic: MAGIC, body: Body::Whole });
    // A major whose body this release can't read: its header alone.
    for major in [OLDEST, NEWEST + 1] {
        let header = [&MAGIC[..], &major.to_be_bytes()].concat();
        assert_eq!(whole.on_disk(&mut Only(&header)).unwrap(), on_disk(major, &[]), "{major}");
    }
    // A history's header, not the records after it.
    let prefixed = kind(Lies::Magic { folder, path: DESKS, magic: MAGIC, body: Body::Prefixed });
    let top = body(&["pens"]);
    let length = u32::try_from(top.len()).unwrap().to_be_bytes();
    let header = [&MAGIC[..], &FIRST.to_be_bytes(), &length, &top].concat();
    assert_eq!(prefixed.on_disk(&mut Only(&header)).unwrap(), on_disk(FIRST, &["pens"]));
    assert_eq!(read(&prefixed, &header[..header.len() - 1]), None, "its header cut short");
}

#[test]
fn a_release_reads_a_file_in_a_major_it_reads_needing_only_features_it_knows() {
    let desk = kind(Lies::Bare { at });
    let file = |major, required: &[&str]| on_disk(major, required).unwrap();
    assert!(desk.reads_file(&file(OLDEST, &[])));
    assert!(desk.reads_file(&file(FIRST, &["pens", "glass"])));
    assert!(!desk.reads_file(&file(NEWEST + 1, &[])), "a newer major");
    assert!(!desk.reads_file(&file(OLDEST - 1, &[])), "an older one");
    assert!(!desk.reads_file(&file(FIRST, &["pens", "inks"])), "a feature it lacks");
}
