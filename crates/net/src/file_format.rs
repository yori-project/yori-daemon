//! A kept file's first bytes: what it is (eight bytes of its own) and the
//! format it was written in (a big-endian `u32`), so a build reads only
//! the formats it says it reads, leaves a later release's alone and says
//! why it reads neither. A build that writes a new format goes on reading
//! the older ones it lists, each body by its format.

use std::ops::RangeInclusive;

/// What a kind of file starts with, the format this build writes, and
/// those it reads (`writes` among them, the newest).
pub struct FileFormat {
    pub magic: &'static [u8; 8],
    pub writes: u32,
    pub reads: RangeInclusive<u32>,
    /// What the file is, in words: "a chat relay's state".
    pub what: &'static str,
}

/// A file's body, and the format it is in.
#[derive(Debug, PartialEq, Eq)]
pub struct Framed<'a> {
    pub format: u32,
    pub body: &'a [u8],
}

/// Why a file isn't one this build reads.
#[derive(Debug, PartialEq, Eq)]
pub enum NotThisFormat {
    /// A later release's, in this format: leave it as it is.
    Newer(u32),
    /// Not such a file, or one in a format this build doesn't read, in
    /// words.
    Unreadable(String),
}

const FORMAT_BYTES: usize = 4;

impl FileFormat {
    /// `body` as such a file, in the format this build writes.
    pub fn frame(&self, body: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.magic.len() + FORMAT_BYTES + body.len());
        bytes.extend(self.magic);
        bytes.extend(self.writes.to_be_bytes());
        bytes.extend(body);
        bytes
    }

    /// The body of `bytes` and its format, when they are such a file in a
    /// format this build reads.
    pub fn unframe<'a>(&self, bytes: &'a [u8]) -> Result<Framed<'a>, NotThisFormat> {
        let Some((magic, rest)) = bytes.split_first_chunk::<8>() else {
            return Err(NotThisFormat::Unreadable(format!("it is cut short, not {}", self.what)));
        };
        if magic != self.magic {
            return Err(NotThisFormat::Unreadable(format!("it isn't {}", self.what)));
        }
        let Some((format, body)) = rest.split_first_chunk::<FORMAT_BYTES>() else {
            return Err(NotThisFormat::Unreadable(format!("it is cut short, not {}", self.what)));
        };
        match u32::from_be_bytes(*format) {
            format if self.reads.contains(&format) => Ok(Framed { format, body }),
            format if format > *self.reads.end() => Err(NotThisFormat::Newer(format)),
            format => Err(NotThisFormat::Unreadable(format!(
                "it is {} in format {format}, which this build doesn't read",
                self.what
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FileFormat, Framed, NotThisFormat};

    const THIS: FileFormat = FileFormat { magic: b"yoritest", writes: 3, reads: 2..=3, what: "a test's file" };

    #[test]
    fn a_build_reads_the_formats_it_says_and_tells_a_newer_one_from_one_it_cant_read() {
        assert_eq!(THIS.unframe(&THIS.frame(b"body")), Ok(Framed { format: 3, body: b"body" }));
        let older = FileFormat { writes: 2, ..THIS }.frame(b"old body");
        assert_eq!(THIS.unframe(&older), Ok(Framed { format: 2, body: b"old body" }), "an older format it still reads");
        let newer = FileFormat { writes: 4, reads: 4..=4, ..THIS }.frame(b"body");
        assert_eq!(THIS.unframe(&newer), Err(NotThisFormat::Newer(4)));
        let oldest = FileFormat { writes: 1, reads: 1..=1, ..THIS }.frame(b"body");
        assert!(matches!(THIS.unframe(&oldest), Err(NotThisFormat::Unreadable(why)) if why.contains("format 1")));
        let other = FileFormat { magic: b"yorielse", ..THIS }.frame(b"body");
        assert!(matches!(THIS.unframe(&other), Err(NotThisFormat::Unreadable(_))));
        assert!(matches!(THIS.unframe(b"yorites"), Err(NotThisFormat::Unreadable(_))));
        assert!(matches!(THIS.unframe(b"yoritest\0\0"), Err(NotThisFormat::Unreadable(_))));
    }
}
