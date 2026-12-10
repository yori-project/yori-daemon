//! Each of a chat's files as bytes: its magic and file major, then its
//! body, Protocol Buffers read and written only through the keeping
//! helpers, so what a later release of the file major wrote that this one
//! doesn't understand is written back by the next rewrite, and a file of
//! a newer major, or one needing a feature this release lacks, is left
//! alone and never written. A file in legacy's format is read by its
//! legacy reader ([`super::legacy`]).
//!
//! An item's format follows its cold file's: one of a format-1 cold file
//! is legacy's, postcard with no header, unless it starts with an item's
//! magic. A conversion writes a legacy chat's items in this file major
//! before the hot file that names the new cold file, so one cut short
//! leaves the legacy cold file named beside items of both. No legacy item
//! can start so: postcard's third value there, an `Option`'s tag, is 0
//! or 1, never `r`.

use super::legacy;
use crate::chat_relay::held::Held;
use crate::chat_relay::session_chat::{ColdFile, HotFile};
use crate::file_body::file_body;
use crate::wire::yori::files::m1 as wire;
use anyhow::{Context as _, Result, bail};
use prost::{Message, Name};
use std::sync::LazyLock;
use yori_net::file_format::{FileFormat, NotThisFormat};
use yori_proto::keeping::{Body, FileBody, FileKind, Kept, Lies, NotRead, NotUnderstood, Rewritten, Step};
use yori_proto::{FileLeftAlone, LeftAlone};

/// The file major of a chat's files this release writes: the next after
/// legacy's format 1, so a 0.1.1 build leaves them alone and this release
/// never takes a legacy body for its own.
const FILE_MAJOR: u32 = 2;

pub(super) const HOT: FileFormat = FileFormat {
    magic: b"yorichat",
    writes: FILE_MAJOR,
    reads: legacy::FORMAT..=FILE_MAJOR,
    what: "a chat's hot file",
};

pub(super) const COLD: FileFormat = FileFormat {
    magic: b"yorichgr",
    writes: FILE_MAJOR,
    reads: legacy::FORMAT..=FILE_MAJOR,
    what: "a generation of a chat's cold file",
};

const ITEM: FileFormat =
    FileFormat { magic: b"yoriitem", writes: FILE_MAJOR, reads: FILE_MAJOR..=FILE_MAJOR, what: "a chat's item" };

/// The most read of a hot file: its followers and the messages taken
/// lately, with room.
pub(super) const MAX_HOT: u64 = 1 << 20;

/// The most read of a cold file: a chat's public state grows with its
/// devices, and its key packages are bounded.
pub(super) const MAX_COLD: u64 = 16 << 20;

/// The most read of one item: the longest thing passed, and its framing.
pub(super) const MAX_ITEM: u64 = (yori_proto::chat::MAX_CHAT_CHANGE as u64) + 1024;

/// The kind of a chat's hot file, the one a chat is read from first: how
/// the daemon's status names a chat set aside whole.
pub(in crate::chat_relay) fn hot_kind() -> &'static str {
    HOT_BODY.kind()
}

/// A live chat's files as they lie on disk, each kind by its name in the
/// chat's folder: never one of a chat renamed out of its place, which no
/// daemon reads again. An item of legacy's has no magic: it is read as
/// its cold file is.
pub(crate) fn file_kinds() -> [FileKind; 3] {
    const LIVE_CHAT: Step = Step::Each(|name| super::session_named(name).is_some());
    const HOT_FILES: &[Step] = &[LIVE_CHAT, Step::Named(super::HOT_FILE)];
    const COLD_FILES: &[Step] = &[LIVE_CHAT, Step::Each(is_cold_file)];
    const ITEM_FILES: &[Step] = &[LIVE_CHAT, Step::Each(|name| super::item_order(name).is_some())];
    [
        HOT_BODY.file_kind(HOT.reads, FILE_MAJOR, magic(&HOT, HOT_FILES)),
        COLD_BODY.file_kind(COLD.reads, FILE_MAJOR, magic(&COLD, COLD_FILES)),
        ITEM_BODY.file_kind(ITEM.reads, FILE_MAJOR, magic(&ITEM, ITEM_FILES)),
    ]
}

/// Whether `name`, in a chat's folder, is a generation of its cold file.
fn is_cold_file(name: &str) -> bool {
    name.strip_prefix(super::COLD_PREFIX).is_some_and(|generation| u64::from_str_radix(generation, 16).is_ok())
}

/// A chat's file of `format`, at `path` in the chats' folder.
fn magic(format: &FileFormat, path: &'static [Step]) -> Lies {
    Lies::Magic { folder: super::dir, path, magic: format.magic, body: Body::Whole }
}

static HOT_BODY: LazyLock<FileBody<wire::ChatRelayHot>> = LazyLock::new(file_body);
static COLD_BODY: LazyLock<FileBody<wire::ChatRelayCold>> = LazyLock::new(file_body);
static ITEM_BODY: LazyLock<FileBody<wire::ChatRelayItem>> = LazyLock::new(file_body);

/// The format a file was read in: legacy's, or this release's file major.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::chat_relay) enum Major {
    Legacy,
    Current,
}

/// A file read: its value, and how.
pub(in crate::chat_relay) struct Decoded<T, W> {
    pub value: T,
    pub read: ReadIn<W>,
}

/// How a file was read: by a legacy reader, or in this release's file
/// major, with what it had that this release doesn't understand.
pub(in crate::chat_relay) enum ReadIn<W> {
    Legacy,
    Current(Kept<W>),
}

impl<W> ReadIn<W> {
    pub fn major(&self) -> Major {
        match self {
            ReadIn::Legacy => Major::Legacy,
            ReadIn::Current(_) => Major::Current,
        }
    }

    /// What it had that this release doesn't understand: none for
    /// legacy's.
    pub fn into_kept(self) -> Option<Kept<W>> {
        match self {
            ReadIn::Legacy => None,
            ReadIn::Current(kept) => Some(kept),
        }
    }
}

/// How a kind of file's bytes are read.
pub(super) type Decode<T, W> = fn(&[u8]) -> Result<Decoded<T, W>, NotDecoded>;

/// Why a file wasn't read.
pub(super) enum NotDecoded {
    /// A later release's (a newer file major, or a feature this release
    /// lacks): left alone, never written.
    Newer(FileLeftAlone),
    /// It isn't such a file, or its values aren't, and why.
    Damaged(String),
}

/// A file's bytes, and what they carry that this release doesn't
/// understand: what the file's next rewrite carries once they are
/// written, so what this release let go of never comes back.
pub(in crate::chat_relay) struct Encoded<W> {
    pub bytes: Vec<u8>,
    pub kept: Kept<W>,
    /// Each item kept whole that one of this release's at its key
    /// replaced, for the relay to say.
    pub replaced: Vec<NotUnderstood>,
}

/// A hot file's bytes, carrying what `kept` holds: never more than is read
/// back.
pub(in crate::chat_relay) fn encode_hot(
    hot: &HotFile,
    kept: Option<&Kept<wire::ChatRelayHot>>,
) -> Result<Encoded<wire::ChatRelayHot>> {
    encode(&HOT, &HOT_BODY, kept, &hot.to_wire(), MAX_HOT)
}

/// A cold file's bytes, carrying what `kept` holds: never more than is
/// read back.
pub(in crate::chat_relay) fn encode_cold(
    cold: &ColdFile<'_>,
    kept: Option<&Kept<wire::ChatRelayCold>>,
) -> Result<Encoded<wire::ChatRelayCold>> {
    encode(&COLD, &COLD_BODY, kept, &cold.to_wire(), MAX_COLD)
}

/// An item's bytes: written once, never rewritten.
pub(super) fn encode_item(item: &Held) -> Result<Vec<u8>> {
    Ok(encode(&ITEM, &ITEM_BODY, None, &item.to_wire(), MAX_ITEM)?.bytes)
}

pub(super) fn decode_hot(bytes: &[u8]) -> Result<Decoded<HotFile, wire::ChatRelayHot>, NotDecoded> {
    decode(&HOT, &HOT_BODY, bytes, legacy::read_hot, HotFile::from_wire)
}

pub(super) fn decode_cold(bytes: &[u8]) -> Result<Decoded<ColdFile<'static>, wire::ChatRelayCold>, NotDecoded> {
    decode(&COLD, &COLD_BODY, bytes, legacy::read_cold, ColdFile::from_wire)
}

/// An item of a cold file in `cold`'s format, and the format it was read
/// in.
pub(super) fn decode_item(bytes: &[u8], cold: Major) -> Result<(Held, Major), NotDecoded> {
    if !bytes.starts_with(ITEM.magic) && cold == Major::Legacy {
        let item = legacy::read_item(bytes).map_err(NotDecoded::Damaged)?;
        return Ok((Held::from_wire(item).map_err(NotDecoded::Damaged)?, Major::Legacy));
    }
    let body = match ITEM.unframe(bytes) {
        Ok(framed) => framed.body,
        Err(not) => return Err(not_this_format(not, ITEM_BODY.kind())),
    };
    let (item, _) = read_body(&ITEM_BODY, body)?;
    Ok((Held::from_wire(item).map_err(NotDecoded::Damaged)?, Major::Current))
}

fn encode<W: Message + Name + Default>(
    format: &FileFormat,
    body: &FileBody<W>,
    kept: Option<&Kept<W>>,
    value: &W,
    most: u64,
) -> Result<Encoded<W>> {
    let written = match kept {
        Some(kept) => kept.write(value),
        None => body.write_new(value).map(|bytes| Rewritten { bytes, replaced: Vec::new() }),
    };
    let Rewritten { bytes: written, replaced } = written.with_context(|| format!("encoding {}", format.what))?;
    let (_, kept) = body.read(&written).with_context(|| format!("reading back {} as encoded", format.what))?;
    let bytes = format.frame(&written);
    if bytes.len() as u64 > most {
        bail!("{} would be {} bytes, more than the {most} read back", format.what, bytes.len());
    }
    Ok(Encoded { bytes, kept, replaced })
}

/// `bytes` as `format`'s file: read by `read_legacy` when it is in
/// legacy's format, else its body through the keeping helpers, each turned
/// into this release's value by `own`.
fn decode<T, W: Message + Name + Default>(
    format: &FileFormat,
    body: &FileBody<W>,
    bytes: &[u8],
    read_legacy: fn(&[u8]) -> Result<W, String>,
    own: fn(W) -> Result<T, String>,
) -> Result<Decoded<T, W>, NotDecoded> {
    let framed = format.unframe(bytes).map_err(|not| not_this_format(not, body.kind()))?;
    let (value, read) = match framed.format {
        legacy::FORMAT => (read_legacy(framed.body).map_err(NotDecoded::Damaged)?, ReadIn::Legacy),
        _ => {
            let (value, kept) = read_body(body, framed.body)?;
            (value, ReadIn::Current(kept))
        }
    };
    Ok(Decoded { value: own(value).map_err(NotDecoded::Damaged)?, read })
}

fn read_body<W: Message + Name + Default>(body: &FileBody<W>, bytes: &[u8]) -> Result<(W, Kept<W>), NotDecoded> {
    body.read(bytes).map_err(|not| match not {
        NotRead::NeedsFeatures(needs) => {
            NotDecoded::Newer(FileLeftAlone { kind: body.kind().into(), why: LeftAlone::Lacks(needs.lacking) })
        }
        malformed => NotDecoded::Damaged(format!("{}: {malformed}", body.kind())),
    })
}

/// Why a file of `kind` isn't in this release's format.
fn not_this_format(not: NotThisFormat, kind: &str) -> NotDecoded {
    match not {
        NotThisFormat::Newer(major) => {
            NotDecoded::Newer(FileLeftAlone { kind: kind.into(), why: LeftAlone::NewerMajor(major) })
        }
        NotThisFormat::Unreadable(why) => NotDecoded::Damaged(why),
    }
}
