//! History files in 0.1.1's formats, read once and written again in the
//! history's file major before the daemon answers anyone. Their entries
//! are postcard, positional, so each is read as the frozen legacy type of
//! its format and turned into Yori's own: format 1's in the older shape
//! whose terminal start has no conversation or folder, format 2's in
//! 0.1.1's. Deleted with legacy.

use super::on_disk::{MAX_NAME, Read, in_order, parts};
use super::stored::Stored;
use anyhow::{Context as _, bail};
use yori_proto::HistoryEntry;
use yori_proto::legacy::{self, history_format_1};

/// History format 1: entries in the shape before a terminal's start said
/// its conversation and folder.
pub(super) const OLDEST: u32 = 1;

/// History format 2, legacy's last.
pub(super) const NEWEST: u32 = 2;

/// What a history file in legacy `format` holds after its first bytes:
/// its session's name (its length a big-endian `u16` first), then its
/// entries, each turned into Yori's own and encoded as this build writes
/// it.
pub(super) fn read_body(format: u32, body: &[u8]) -> anyhow::Result<Read> {
    let (name, rest) = header(body)?;
    let (parts, torn) = parts(rest)?;
    let entries = parts.into_iter().map(|part| entry(format, part).map(Stored::new));
    let entries = entries.collect::<anyhow::Result<Vec<Stored>>>()?;
    in_order(&entries)?;
    Ok(Read { name, header: None, entries, torn, older: true, refused: Vec::new() })
}

fn header(body: &[u8]) -> anyhow::Result<(String, &[u8])> {
    let Some((len, after)) = body.split_first_chunk::<2>() else { bail!("it ends in its header") };
    let len = usize::from(u16::from_be_bytes(*len));
    if len > MAX_NAME || after.len() < len {
        bail!("its session's name can't be read");
    }
    let (name, rest) = after.split_at(len);
    let name = std::str::from_utf8(name).context("its session's name isn't UTF-8")?.to_string();
    Ok((name, rest))
}

fn entry(format: u32, bytes: &[u8]) -> anyhow::Result<HistoryEntry> {
    let read = match format {
        OLDEST => postcard::from_bytes::<history_format_1::HistoryEntry>(bytes).map(Into::into),
        _ => postcard::from_bytes::<legacy::HistoryEntry>(bytes).map(Into::into),
    };
    read.context("an entry can't be read")
}
