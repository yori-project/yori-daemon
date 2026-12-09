//! Bodies as a later release of the file major writes them, built field by
//! field, so a test can put in what this release doesn't know: a field, a
//! kind of part or item, an enum number. Each message's fields go in
//! number order, those this release doesn't know last, and a zero isn't
//! written, as the keeping helpers and proto3 write them, so a body this
//! release writes back unchanged compares byte for byte.

use prost::encoding::{WireType, encode_key, encode_varint};

/// Field `field`: a number, or nothing when it is 0.
pub(crate) fn number(field: u32, value: u64) -> Vec<u8> {
    if value == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    encode_key(field, WireType::Varint, &mut out);
    encode_varint(value, &mut out);
    out
}

/// Field `field`: a length, then `bytes`.
pub(crate) fn message(field: u32, bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    encode_key(field, WireType::LengthDelimited, &mut out);
    encode_varint(bytes.len() as u64, &mut out);
    out.extend(bytes);
    out
}

/// Field `field`: text.
pub(crate) fn text(field: u32, text: &str) -> Vec<u8> {
    message(field, text.as_bytes())
}

/// Part `id`, a pane of `terminal`, with `later` in its pane.
pub(crate) fn pane(id: u64, terminal: u64, later: &[u8]) -> Vec<u8> {
    part(id, &message(1, &[number(1, terminal), later.to_vec()].concat()))
}

/// Part `id`, splitting `first` and `second` along axis number `axis`.
pub(crate) fn split(id: u64, axis: u64, ratio: u64, first: u64, second: u64) -> Vec<u8> {
    let split = [number(1, axis), number(2, ratio), number(3, first), number(4, second)].concat();
    part(id, &message(2, &split))
}

/// Part `id`, of a kind this release doesn't know.
pub(crate) fn later_part(id: u64) -> Vec<u8> {
    part(id, &message(3, &text(1, "a later kind of part")))
}

fn part(id: u64, kind: &[u8]) -> Vec<u8> {
    [number(1, id), message(2, kind)].concat()
}

/// Tab `id`, with `parts`, then `later`.
pub(crate) fn tab(id: u64, parts: &[Vec<u8>], later: &[u8]) -> Vec<u8> {
    let parts = parts.iter().flat_map(|part| message(2, part));
    [number(1, id), parts.collect(), later.to_vec()].concat()
}

/// Session `id`'s tabs.
pub(crate) fn session(id: u64, tabs: &[Vec<u8>]) -> Vec<u8> {
    [number(1, id), tabs.iter().flat_map(|tab| message(2, tab)).collect()].concat()
}

/// Pinned folder `id`, in group `group` (0: at the top), with `later` in
/// the folder and `later_item` in the item.
pub(crate) fn folder(id: u64, group: u64, path: &str, later: &[u8], later_item: &[u8]) -> Vec<u8> {
    let folder = message(1, &[text(1, path), later.to_vec()].concat());
    [number(1, id), number(2, group), message(3, &folder), later_item.to_vec()].concat()
}

/// Pinned group `id`, named `name`.
pub(crate) fn group(id: u64, name: &str) -> Vec<u8> {
    [number(1, id), message(3, &message(2, &text(1, name)))].concat()
}

/// Pinned item `id`, of a kind this release doesn't know, in group
/// `group`.
pub(crate) fn later_item(id: u64, group: u64) -> Vec<u8> {
    [number(1, id), number(2, group), message(3, &message(3, &text(1, "a later kind of item")))].concat()
}

/// A body of `sessions` and `pins`, then `later`.
pub(crate) fn body(sessions: &[Vec<u8>], pins: &[Vec<u8>], later: &[u8]) -> Vec<u8> {
    let sessions = sessions.iter().flat_map(|session| message(2, session));
    let pins = pins.iter().flat_map(|item| message(3, item));
    [sessions.collect(), pins.collect(), later.to_vec()].concat()
}
