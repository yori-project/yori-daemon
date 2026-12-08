//! Which build a `yori` binary is: 12 hex digits of a 64-bit FNV-1a hash
//! over the file, a word at a time. Stable across Rust
//! versions, unlike std's hasher: build ids are compared between
//! different binaries.
//!
//! A crate of its own so that it is optimised in debug builds too (the
//! workspace's `[profile.dev.package.yori-build-id]`): a daemon hashes its
//! binary, about 100 MB in a debug build, before it listens, and
//! unoptimised that took over a second on a busy machine.

use std::io::{Read, Write};

const PRIME: u64 = 0x0000_0100_0000_01b3;
const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

/// How much is read at a time.
const BLOCK: usize = 1 << 20;

/// The hash so far of the bytes it has been given, whatever sizes they
/// came in: the file's 8-byte words, then the bytes past the last whole
/// word one at a time, then the length.
struct Hasher {
    h: u64,
    len: u64,
    /// The start of a word not yet whole.
    part: [u8; 8],
    parted: usize,
}

impl Hasher {
    fn new() -> Hasher {
        Hasher { h: OFFSET, len: 0, part: [0; 8], parted: 0 }
    }

    fn word(&mut self, word: [u8; 8]) {
        self.h = (self.h ^ u64::from_le_bytes(word)).wrapping_mul(PRIME);
    }

    fn update(&mut self, mut bytes: &[u8]) {
        self.len += bytes.len() as u64;
        if self.parted > 0 {
            let take = (8 - self.parted).min(bytes.len());
            self.part[self.parted..self.parted + take].copy_from_slice(&bytes[..take]);
            self.parted += take;
            bytes = &bytes[take..];
            if self.parted < 8 {
                return;
            }
            self.word(self.part);
            self.parted = 0;
        }
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            self.word(*word);
        }
        self.part[..rest.len()].copy_from_slice(rest);
        self.parted = rest.len();
    }

    fn finish(mut self) -> String {
        for i in 0..self.parted {
            self.h = (self.h ^ u64::from(self.part[i])).wrapping_mul(PRIME);
        }
        let h = (self.h ^ self.len).wrapping_mul(PRIME);
        format!("{:012x}", h >> 16)
    }
}

/// The build id of what `from` reads, from where it is now to its end.
pub fn hash(from: &mut impl Read) -> std::io::Result<String> {
    copy(from, &mut std::io::sink())
}

/// Copy what `from` reads, from where it is now to its end, to `to`, and
/// say the build id of exactly the bytes written: one pass, so a copy is
/// the bytes hashed even if the file changes while it is read.
pub fn copy(from: &mut impl Read, to: &mut impl Write) -> std::io::Result<String> {
    let mut hasher = Hasher::new();
    let mut buf = vec![0u8; BLOCK];
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hasher.update(&buf[..n]);
        to.write_all(&buf[..n])?;
    }
    Ok(hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hash as it was first written (a whole block at a time, the
    /// bytes past the last word of the last one by one): ids made by
    /// installed builds must still match.
    fn by_blocks(bytes: &[u8]) -> String {
        let mut h = OFFSET;
        for block in bytes.chunks(BLOCK) {
            let (words, rest) = block.as_chunks::<8>();
            for word in words {
                h = (h ^ u64::from_le_bytes(*word)).wrapping_mul(PRIME);
            }
            for &b in rest {
                h = (h ^ u64::from(b)).wrapping_mul(PRIME);
            }
        }
        h = (h ^ bytes.len() as u64).wrapping_mul(PRIME);
        format!("{:012x}", h >> 16)
    }

    /// Reads in pieces of the sizes given, over and over.
    struct Pieces<'a> {
        bytes: &'a [u8],
        sizes: &'a [usize],
        at: usize,
    }

    impl Read for Pieces<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let size = self.sizes[self.at % self.sizes.len()];
            self.at += 1;
            let n = size.min(buf.len()).min(self.bytes.len());
            buf[..n].copy_from_slice(&self.bytes[..n]);
            self.bytes = &self.bytes[n..];
            Ok(n)
        }
    }

    #[test]
    fn the_id_is_the_same_whatever_sizes_reads_come_back_in() {
        let bytes: Vec<u8> =
            (0..(BLOCK * 2 + 13) as u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        for len in [0, 1, 7, 8, 9, 100, BLOCK - 1, BLOCK, BLOCK + 5, bytes.len()] {
            let want = by_blocks(&bytes[..len]);
            assert_eq!(want.len(), 12);
            for sizes in [&[usize::MAX][..], &[1], &[3, 5, 7], &[8], &[BLOCK - 3, 11]] {
                let mut copied = Vec::new();
                let mut from = Pieces { bytes: &bytes[..len], sizes, at: 0 };
                assert_eq!(copy(&mut from, &mut copied).unwrap(), want, "{len} bytes in pieces of {sizes:?}");
                assert_eq!(copied, &bytes[..len]);
            }
            assert_eq!(hash(&mut &bytes[..len]).unwrap(), want);
        }
        assert_ne!(by_blocks(b"a"), by_blocks(b"b"));
    }
}
