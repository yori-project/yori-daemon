//! How a connection on a daemon's local socket opens: a preamble, or a
//! legacy hello, told apart by the first four bytes.

use super::MAGIC;
use super::preamble::decode_offer;
use crate::major::Majors;
use crate::{Reader, reader};
use anyhow::{Context as _, Result};
use tokio::io::{AsyncRead, AsyncReadExt as _};

/// What a connection opened with.
pub enum Opening<R> {
    /// A preamble offering `offered`, read whole from `r`, which the
    /// daemon answers before anything else.
    Preamble { offered: Majors, r: R },
    /// Anything else: a legacy frame's length (a legacy frame is at most
    /// 16 MiB, so its first byte is 0 or 1, never `Y`), its bytes put back
    /// in the legacy reader they came from.
    Legacy(Reader<R>),
}

/// The opening of a connection read from `r`; `None` if it closed before
/// four bytes came.
pub async fn read_opening<R: AsyncRead + Unpin>(mut r: R) -> Result<Option<Opening<R>>> {
    let mut first = [0u8; MAGIC.len()];
    if r.read_exact(&mut first).await.is_err() {
        return Ok(None);
    }
    if first != MAGIC {
        let mut legacy = reader(r);
        legacy.read_buffer_mut().extend_from_slice(&first);
        return Ok(Some(Opening::Legacy(legacy)));
    }
    let mut offer = [0u8; 2];
    r.read_exact(&mut offer).await.context("a preamble cut short")?;
    Ok(Some(Opening::Preamble { offered: decode_offer(offer), r }))
}
