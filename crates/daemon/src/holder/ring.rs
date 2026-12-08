//! The last [`RING_BYTES`] of a terminal's output, numbered by byte offset.

use std::collections::VecDeque;

/// How much output a holder keeps per terminal.
pub const RING_BYTES: usize = 1 << 20;

/// Output bytes numbered from 0 (the program's first byte). Only the newest
/// `cap` bytes are kept; offsets keep counting.
pub struct Ring {
    bytes: VecDeque<u8>,
    cap: usize,
    /// The offset just after the newest byte: everything ever written.
    end: u64,
}

impl Ring {
    /// An empty ring keeping at most `cap` bytes (at least 1).
    pub fn new(cap: usize) -> Ring {
        Ring { bytes: VecDeque::new(), cap: cap.max(1), end: 0 }
    }

    /// The offset of the oldest byte still kept.
    pub fn start(&self) -> u64 {
        self.end - self.bytes.len() as u64
    }

    /// The offset just after the newest byte: how much was ever written.
    pub fn end(&self) -> u64 {
        self.end
    }

    /// Append `data`, dropping the oldest bytes beyond the capacity.
    pub fn push(&mut self, data: &[u8]) {
        self.end += data.len() as u64;
        // Only the tail of a write bigger than the ring can be kept.
        let data = &data[data.len().saturating_sub(self.cap)..];
        let over = (self.bytes.len() + data.len()).saturating_sub(self.cap);
        self.bytes.drain(..over);
        self.bytes.extend(data);
    }

    /// Up to `max` bytes from offset `from`, or from the oldest byte kept if
    /// `from` is older. Returns the offset of the first byte returned.
    pub fn read_from(&self, from: u64, max: usize) -> (u64, Vec<u8>) {
        let at = from.clamp(self.start(), self.end);
        let skip = usize::try_from(at - self.start()).unwrap_or(usize::MAX);
        (at, self.bytes.iter().skip(skip).take(max).copied().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_count_every_byte_and_only_the_newest_are_kept() {
        let mut r = Ring::new(8);
        assert_eq!((r.start(), r.end()), (0, 0));
        r.push(b"hello");
        assert_eq!(r.read_from(0, 100), (0, b"hello".to_vec()));
        r.push(b" world");
        assert_eq!((r.start(), r.end()), (3, 11));
        assert_eq!(r.read_from(0, 100), (3, b"lo world".to_vec()), "older bytes are gone: it starts later");
        assert_eq!(r.read_from(6, 100), (6, b"world".to_vec()));
        assert_eq!(r.read_from(6, 2), (6, b"wo".to_vec()));
        assert_eq!(r.read_from(11, 100), (11, Vec::new()));
        assert_eq!(r.read_from(99, 100), (11, Vec::new()), "a position past the end reads nothing");
    }

    #[test]
    fn a_write_bigger_than_the_ring_keeps_its_tail() {
        let mut r = Ring::new(4);
        r.push(b"ab");
        r.push(b"0123456789");
        assert_eq!((r.start(), r.end()), (8, 12));
        assert_eq!(r.read_from(0, 100), (8, b"6789".to_vec()));
    }

    #[test]
    fn the_holder_keeps_one_mebibyte() {
        let mut r = Ring::new(RING_BYTES);
        let chunk = vec![b'x'; 64 << 10];
        for _ in 0..20 {
            r.push(&chunk);
        }
        assert_eq!(r.end(), 20 * (64 << 10));
        assert_eq!(r.end() - r.start(), RING_BYTES as u64);
    }
}
