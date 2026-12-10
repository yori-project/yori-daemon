//! A kind of file as it lies on disk: where its files are, how their file
//! major is said, what this release reads of it, and what one file of it
//! requires. A hand-over checks every file on disk by these, so each kind
//! says them once, beside its own code, and a build says what it reads
//! from the same.

use std::io::{ErrorKind, Read};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::body::required;
use super::text::required_in_json;
use crate::FileReading;

/// The bytes of a big-endian `u32`, a binary file's major, and a length
/// before a part of one.
const NUMBER_BYTES: usize = 4;

/// The bytes of a binary file's magic.
const MAGIC_BYTES: usize = 8;

/// A kind of file this release keeps or reads.
#[derive(Debug, Clone)]
pub struct FileKind {
    /// Its name, as its schema's `(yori.file)` says (`sessions`).
    pub kind: String,
    /// The file majors this release reads, legacy's numbers among them.
    pub reads: RangeInclusive<u32>,
    /// The first file major of the versioning flow: a file below it is
    /// legacy's, whose body says no required features.
    pub first_major: u32,
    /// The features of it this release knows.
    pub knows: Vec<String>,
    /// Where its files are, and how their major is said.
    pub lies: Lies,
}

/// Where a kind's files are under a home, and how their major is said.
#[derive(Debug, Clone)]
pub enum Lies {
    /// At places of its own (`at` lists them, under a home), each starting
    /// with its file major as a bare big-endian `u32`, its body after.
    Bare { at: fn(&Path) -> std::io::Result<Vec<PathBuf>> },
    /// At `path` in `folder` (of a home), each starting with `magic` and
    /// its file major. Only the places `path` leads to are its files:
    /// whatever else the folder holds (another kind's, a copy set aside)
    /// is never taken for one, whatever its first bytes.
    Magic { folder: fn(&Path) -> PathBuf, path: &'static [Step], magic: &'static [u8; MAGIC_BYTES], body: Body },
    /// A JSON file at `at` (of a home), its file major under `key`.
    Text { at: fn(&Path) -> PathBuf, key: &'static str },
}

/// One step of the path from a folder to a kind's files.
#[derive(Debug, Clone, Copy)]
pub enum Step {
    /// The entry of this name.
    Named(&'static str),
    /// Every entry whose name this says is one, but for those starting
    /// with a dot (a write not yet renamed into place).
    Each(fn(&str) -> bool),
    /// Each of these steps in turn: a part of a path several kinds share.
    Steps(&'static [Step]),
}

/// Where a binary file's top message is, after its header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Body {
    /// All the rest of the file.
    Whole,
    /// A big-endian `u32` length and that many bytes, records after it
    /// (a history file's header).
    Prefixed,
}

/// What one file of a kind says of itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnDisk {
    pub major: u32,
    /// The features it requires: none for a file of legacy's, and none
    /// told for one of a file major this release doesn't read, whose
    /// layout it can't know.
    pub required: Vec<String>,
}

impl FileKind {
    /// What this release reads of the kind, as a successor says it.
    pub fn reading(&self) -> FileReading {
        FileReading { kind: self.kind.clone(), majors: self.reads.clone().collect(), features: self.knows.clone() }
    }

    /// Whether this release reads a file that says `on_disk` of itself: in
    /// a file major it reads, requiring no feature it lacks. One it doesn't
    /// it leaves alone.
    pub fn reads_file(&self, on_disk: &OnDisk) -> bool {
        self.reads.contains(&on_disk.major) && on_disk.required.iter().all(|feature| self.knows.contains(feature))
    }

    /// What `file`, one of this kind, says of itself, read only as far as
    /// that needs: its header alone when its file major is one whose body
    /// this release can't read. None when it isn't such a file, or doesn't
    /// decode; an error only when it can't be read.
    pub fn on_disk(&self, file: &mut impl Read) -> std::io::Result<Option<OnDisk>> {
        match &self.lies {
            Lies::Bare { .. } => self.binary(file, None, Body::Whole),
            Lies::Magic { magic, body, .. } => self.binary(file, Some(magic), *body),
            Lies::Text { key, .. } => self.text(file, key),
        }
    }

    fn binary(
        &self,
        file: &mut impl Read,
        magic: Option<&[u8; MAGIC_BYTES]>,
        body: Body,
    ) -> std::io::Result<Option<OnDisk>> {
        if let Some(magic) = magic
            && read_bytes::<MAGIC_BYTES>(file)?.as_ref() != Some(magic)
        {
            return Ok(None);
        }
        let Some(major) = read_number(file)? else { return Ok(None) };
        if !self.tells_features(major) {
            return Ok(Some(OnDisk { major, required: Vec::new() }));
        }
        let Some(top) = top_message(file, body)? else { return Ok(None) };
        Ok(required(&top).ok().map(|required| OnDisk { major, required }))
    }

    fn text(&self, file: &mut impl Read, key: &str) -> std::io::Result<Option<OnDisk>> {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let Ok(text) = std::str::from_utf8(&bytes) else { return Ok(None) };
        let Ok(value) = serde_json::from_str::<Value>(text) else { return Ok(None) };
        let Some(major) = value.get(key).and_then(Value::as_u64).and_then(|m| u32::try_from(m).ok()) else {
            return Ok(None);
        };
        if !self.tells_features(major) {
            return Ok(Some(OnDisk { major, required: Vec::new() }));
        }
        Ok(required_in_json(text).ok().map(|required| OnDisk { major, required }))
    }

    /// A file in `major` says its features where this release looks for
    /// them: one of the flow's majors it reads.
    fn tells_features(&self, major: u32) -> bool {
        major >= self.first_major && major <= *self.reads.end()
    }
}

/// The top message of a binary file, after its header: none when it is
/// cut short.
fn top_message(file: &mut impl Read, body: Body) -> std::io::Result<Option<Vec<u8>>> {
    let mut top = Vec::new();
    match body {
        Body::Whole => {
            file.read_to_end(&mut top)?;
        }
        Body::Prefixed => {
            let Some(length) = read_number(file)? else { return Ok(None) };
            file.take(length.into()).read_to_end(&mut top)?;
            if top.len() != usize::try_from(length).unwrap_or(usize::MAX) {
                return Ok(None);
            }
        }
    }
    Ok(Some(top))
}

/// A big-endian `u32` read from `file`: none when it is cut short.
fn read_number(file: &mut impl Read) -> std::io::Result<Option<u32>> {
    Ok(read_bytes::<NUMBER_BYTES>(file)?.map(u32::from_be_bytes))
}

/// `N` bytes read from `file`: none when it is cut short.
fn read_bytes<const N: usize>(file: &mut impl Read) -> std::io::Result<Option<[u8; N]>> {
    let mut bytes = [0; N];
    match file.read_exact(&mut bytes) {
        Ok(()) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::UnexpectedEof => Ok(None),
        Err(e) => Err(e),
    }
}
