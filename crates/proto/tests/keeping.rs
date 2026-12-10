//! The keeping helpers, on an example file (`keeping/example/`): a desk,
//! as this release knows it and as a later release of its major writes
//! it, read and rewritten by this release, and what it writes compared,
//! byte for byte, with what the later release would have written.

mod bodies;
mod file_kinds;
mod lists;
mod maps;
mod records;
mod text;
mod utf8;

use prost::Message;
use yori_proto::keeping::{FileBody, Kept};

/// The example's generated code: this release's desk and the later one's.
#[allow(dead_code, reason = "the example's generated code has more than the tests use")]
mod generated {
    include!("keeping/example/generated/mod.rs");
}

use generated::yori::files::m1 as this;
use generated::yori::later::m1 as later;

/// The example's schemas, as a crate's generated descriptors.
const DESCRIPTORS: &[u8] = include_bytes!("keeping/example/generated/descriptors.binpb");

/// The features this release knows of a desk.
const KNOWS: &[&str] = &["pens", "glass"];

fn desk_body() -> FileBody<this::Desk> {
    FileBody::new(DESCRIPTORS, KNOWS).unwrap()
}

/// A drawer as the later release writes it, with a depth this release
/// doesn't know.
fn later_drawer(id: u64, label: &str) -> later::Drawer {
    later::Drawer { id, label: label.into(), depth: id as u32 * 10, ..Default::default() }
}

/// What the later release wrote: fields this release doesn't know at the
/// top (text, packed and unpacked numbers, a message), in the lamp, in
/// each drawer and in the one spare.
fn later_desk(drawers: Vec<later::Drawer>) -> later::Desk {
    later::Desk {
        name: "study".into(),
        lamp: Some(later::Lamp { watts: 40, dimmable: true }),
        drawers,
        spares: [("left".to_string(), later_drawer(9, "spare"))].into(),
        colour: "green".into(),
        sizes: vec![1, 2, 300],
        marks: vec![4, 5],
        spare_lamp: Some(later::Lamp { watts: 7, dimmable: false }),
        ..Default::default()
    }
}

/// `written` read by this release.
fn read(written: &later::Desk) -> (this::Desk, Kept<this::Desk>) {
    desk_body().read(&written.encode_to_vec()).unwrap()
}

/// `written` read by this release, changed by `change` and written again.
fn rewritten(written: &later::Desk, change: impl FnOnce(&mut this::Desk)) -> Vec<u8> {
    let (mut desk, kept) = read(written);
    change(&mut desk);
    kept.write(&desk).unwrap().bytes
}

/// `bytes` as the later release reads them, every field in them once: the
/// later release's own encoding of what it read is as long.
fn read_back(bytes: &[u8]) -> later::Desk {
    let desk = later::Desk::decode(bytes).unwrap();
    assert_eq!(desk.encoded_len(), bytes.len(), "a field written twice, or one the later release can't read");
    desk
}

fn labels(desk: &later::Desk) -> Vec<&str> {
    desk.drawers.iter().map(|drawer| drawer.label.as_str()).collect()
}
