//! Saving a screen exactly and restoring it through libghostty-vt's snapshot
//! format, and what a snapshot says about itself before it is decoded.

use crate::raw::Raw;
use crate::sink::Sink;
use crate::{DEFAULT_SCROLLBACK, Screen, UNUSABLE, check_size, redraw};
use anyhow::{Context as _, Result, bail};
use std::ptr::NonNull;

/// The largest snapshot [`Screen::from_snapshot`] reads: far more than
/// [`DEFAULT_SCROLLBACK`] lines at [`MAX_COLS`](crate::MAX_COLS) take.
pub const MAX_SNAPSHOT: usize = 256 << 20;

/// The Ghostty commit this crate was built from: snapshots are only sure
/// to read back on the same one.
pub const GHOSTTY_COMMIT: &str = env!("YORI_GHOSTTY_COMMIT");

/// The format version a snapshot says it is in (its envelope:
/// `GHOSTSNP`, then a little-endian `u16`), if it looks like one.
pub fn snapshot_format(snapshot: &[u8]) -> Option<u16> {
    let rest = snapshot.strip_prefix(b"GHOSTSNP")?;
    let version: [u8; 2] = rest.get(..2)?.try_into().ok()?;
    Some(u16::from_le_bytes(version))
}

/// The screen size a snapshot's terminal header gives, read without
/// decoding anything (its record's checksum isn't checked): the columns and
/// rows at the start of the first TERMINAL record's payload. `None` if
/// there is none to be found; the decoder then refuses the snapshot.
///
/// The layout (Ghostty's `src/terminal/snapshot/`): a 10-byte envelope,
/// then records, each a little-endian `u16` tag, `u32` payload length and
/// `u32` checksum, then the payload. TERMINAL (tag 1) is the first record
/// the decoder knows; records it doesn't know may come before it and are
/// skipped, as here.
pub fn snapshot_size(snapshot: &[u8]) -> Option<(u16, u16)> {
    const ENVELOPE: usize = 10;
    const HEADER: usize = 10;
    const TERMINAL: u16 = 1;
    snapshot_format(snapshot)?;
    let mut at = ENVELOPE;
    loop {
        let header = snapshot.get(at..at.checked_add(HEADER)?)?;
        let tag = u16::from_le_bytes([header[0], header[1]]);
        let len = usize::try_from(u32::from_le_bytes([header[2], header[3], header[4], header[5]])).ok()?;
        let payload = at + HEADER;
        if tag == TERMINAL {
            let size = snapshot.get(payload..payload.checked_add(4)?)?;
            return Some((u16::from_le_bytes([size[0], size[1]]), u16::from_le_bytes([size[2], size[3]])));
        }
        at = payload.checked_add(len)?;
    }
}

impl Screen {
    /// libghostty-vt's snapshot of this screen: the whole terminal, both
    /// screens and all of the scrollback, styles, modes, palette, title,
    /// working directory, cursor and parser state. For saving a screen
    /// exactly (a planned daemon restart); [`Screen::from_snapshot`] reads
    /// it back. Version [`snapshot_format`] of a format with no
    /// compatibility promise across Ghostty builds, so keep
    /// [`GHOSTTY_COMMIT`] with it. Fails on an unusable screen.
    pub fn snapshot(&self) -> Result<Vec<u8>> {
        self.raw.as_ref().context(UNUSABLE)?.snapshot()
    }

    /// The screen a [`Screen::snapshot`] saved, keeping
    /// [`DEFAULT_SCROLLBACK`] lines from now on. `bytes` may be anything (a
    /// damaged file, another Ghostty build's snapshot): at most
    /// [`MAX_SNAPSHOT`] bytes are read, a size beyond [`MAX_COLS`](crate::MAX_COLS) ×
    /// [`MAX_ROWS`](crate::MAX_ROWS) is refused before the library decodes anything (read
    /// from the snapshot's terminal header, [`snapshot_size`]), and the
    /// library checks every record; any of these is an error, never a
    /// panic. This wrapper's settings (scrollback
    /// limit, sequence tracking, event callbacks) are set up afresh: the
    /// snapshot doesn't carry them, and no events are reported for what it
    /// restores.
    pub fn from_snapshot(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_SNAPSHOT {
            bail!("a snapshot of {} bytes is bigger than the {MAX_SNAPSHOT} bytes read", bytes.len());
        }
        // So a huge size is never allocated for. Not yet checked (the
        // decoder checks the record), so checked again after decoding.
        if let Some((cols, rows)) = snapshot_size(bytes) {
            check_size(cols, rows).context("the snapshot's screen")?;
        }
        let raw = Raw::from_snapshot(bytes, redraw::MAX_CONTINUATION)?;
        let (cols, rows) = raw.size();
        check_size(cols, rows).context("the snapshot's screen")?;
        let sink = NonNull::from(Box::leak(Box::new(Sink::default())));
        // From here on `Drop` frees the sink, and `raw` frees itself.
        let mut screen = Screen { raw: None, sink, size: (cols, rows), scrollback: DEFAULT_SCROLLBACK };
        screen.configure(&raw)?;
        screen.raw = Some(raw);
        Ok(screen)
    }
}
