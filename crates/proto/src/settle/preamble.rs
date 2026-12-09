//! The preamble: what the connecting side of a local socket writes first.

use super::MAGIC;
use crate::major::Majors;

/// A preamble's length: [`MAGIC`], then the lowest and the highest major
/// it offers, one byte each.
pub const PREAMBLE_BYTES: usize = 6;

/// The preamble offering `majors`, those after legacy the connecting side
/// speaks.
pub fn encode_preamble(majors: Majors) -> [u8; PREAMBLE_BYTES] {
    let [m0, m1, m2, m3] = MAGIC;
    [m0, m1, m2, m3, majors.lowest, majors.highest]
}

/// The majors a preamble offers, from its two bytes after [`MAGIC`]:
/// what they say, which [`answer_to`](super::answer::answer_to) checks.
pub fn decode_offer(bytes: [u8; 2]) -> Majors {
    Majors { lowest: bytes[0], highest: bytes[1] }
}
