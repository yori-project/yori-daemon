//! History from before a pane attached (docs/sessions.md,
//! "History before attaching").
//!
//! A redraw carries only the visible screen. A screen's **history** is the
//! last rows of its primary screen's scrollback, written out as text with
//! its colours and attributes ([`history`]), for a receiver that has just
//! been made fresh at the same size: fed there, then
//! [`crate::Screen::end_history`], every row of it is in the receiver's
//! scrollback and its visible screen is blank again, ready for the redraw.
//!
//! The rows are formatted with soft wraps kept, so a later resize reflows
//! them as it does the receiver's own lines. The formatter writes erased
//! cells at the start of a wrapped line's next row as a cursor move, which
//! can't wrap (the redraw's [`crate::redraw`] has the same gap), so the
//! result is checked on a fresh terminal, and written with each row on a
//! line of its own if its text differs.

use crate::ffi::{self, mode};
use crate::raw::{Format, Raw, Rows, extra};
use crate::redraw;
use anyhow::Result;

/// Rows of history written out, and their bytes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct History {
    /// Text with SGR colours and attributes, rows separated by CRLF where
    /// they aren't soft-wrapped. Nothing else: no cursor, modes or title.
    pub bytes: Vec<u8>,
    /// How many of the screen's scrollback rows it holds (the newest).
    pub rows: usize,
}

/// What [`crate::Screen::end_history`] writes once the rows are in: the pen
/// back to its default (so the line feeds below don't fill rows with a
/// colour), then each row the history left on the visible screen pushed
/// into the scrollback by line feeds at the bottom, then the cursor home.
pub(crate) fn end(rows: u16, cursor: (u16, u16)) -> Vec<u8> {
    let (x, y) = cursor;
    let mut out = b"\x1b[0m".to_vec();
    // The last row ends the line it is on.
    let mut used = y;
    if x > 0 {
        out.extend(b"\r\n");
        used = (y + 1).min(rows.saturating_sub(1));
    }
    if used > 0 {
        out.extend(format!("\x1b[{rows};1H").into_bytes());
        out.extend(std::iter::repeat_n(b'\n', usize::from(used)));
        out.extend(b"\x1b[H");
    }
    out
}

/// At most `lines` of `term`'s newest scrollback rows (of its primary
/// screen, while a program is on the alternate one), at most `max_bytes`
/// long: fewer, the oldest left out, when they don't fit. Empty when there
/// is no scrollback.
pub(crate) fn history(term: &Raw, lines: usize, max_bytes: usize) -> Result<History> {
    let copy;
    let primary = if term.active_screen() == Some(ffi::SCREEN_ALTERNATE) {
        let alt = redraw::ALT_SCREEN_MODES.into_iter().find(|&m| term.mode(mode(m, false))).unwrap_or(1049);
        match redraw::primary_copy(term, alt) {
            Some(c) => {
                copy = c;
                &copy
            }
            // Without a copy there's no primary screen to read.
            None => return Ok(History::default()),
        }
    } else {
        term
    };
    let mut rows = primary.scrollback_rows().min(lines);
    while rows > 0 {
        let len = match rows_within(primary, rows, max_bytes)? {
            Ok(bytes) => return Ok(History { bytes, rows }),
            Err(len) => len,
        };
        // Fewer, in proportion, and a little under so one more try is
        // usually the last; always fewer than before.
        let fit = (rows as u128 * max_bytes as u128 / len as u128) as usize;
        rows = (fit - fit / 16).min(rows - 1);
    }
    Ok(History::default())
}

// How often the rows have been written out and checked, in this thread
// (tests: a history past the byte bound isn't checked for each try).
#[cfg(test)]
thread_local! {
    pub(crate) static WORK: std::cell::Cell<(u32, u32)> = const { std::cell::Cell::new((0, 0)) };
}

fn count(formats: u32, checks: u32) {
    #[cfg(test)]
    WORK.with(|w| w.set((w.get().0 + formats, w.get().1 + checks)));
    let _ = (formats, checks);
}

/// The newest `rows` scrollback rows of `term`, soft wraps kept unless
/// they wouldn't land the same, if they fit in `max_bytes`; otherwise how
/// long they are. Rows too long are written out once and never checked:
/// only rows that fit are, and written out again without their soft wraps
/// only if they don't land the same. The formatter leaves out blank rows
/// at the end: a line break for each puts them back.
fn rows_within(term: &Raw, rows: usize, max_bytes: usize) -> Result<std::result::Result<Vec<u8>, usize>> {
    let text = term.last_history_text(rows)?;
    let blank = text.iter().rev().take_while(|row| row.is_empty()).count();
    let format = |unwrap| Format { emit: ffi::FORMAT_VT, unwrap, trim: true, extra: extra(false) };
    // A line break ends the last row written, then one for each blank row.
    let with_blank = |mut bytes: Vec<u8>| {
        let breaks = if blank == rows {
            bytes.clear();
            blank
        } else if blank > 0 {
            blank + 1
        } else {
            0
        };
        bytes.extend(b"\r\n".repeat(breaks));
        bytes
    };
    let kept = with_blank(term.format(format(true), Rows::LastHistory(rows))?);
    count(1, 0);
    if kept.len() > max_bytes {
        return Ok(Err(kept.len()));
    }
    count(0, 1);
    if lands_the_same(term, &text, &kept) {
        return Ok(Ok(kept));
    }
    let plain = with_blank(term.format(format(false), Rows::LastHistory(rows))?);
    count(1, 0);
    Ok(if plain.len() > max_bytes { Err(plain.len()) } else { Ok(plain) })
}

/// Whether `bytes`, fed to a fresh terminal of `term`'s size and ended as
/// a receiver ends them, leave `text` (the rows they were made from) in
/// its scrollback.
fn lands_the_same(term: &Raw, text: &[String], bytes: &[u8]) -> bool {
    let (cols, height) = term.size();
    let Ok(mut fresh) = Raw::new(cols, height) else { return true };
    // Room for every row, whole pages being dropped (as `Screen` keeps).
    let room = text.len() + usize::from(height) + 2 * crate::PAGE_CELLS.div_ceil(usize::from(cols.max(1)));
    let unlimited = fresh.set_usize(ffi::OPT_SCROLLBACK_MAX_BYTES, None, "lifting the scrollback byte limit");
    if unlimited.and_then(|()| fresh.set_usize(ffi::OPT_SCROLLBACK_MAX_LINES, Some(room), "scrollback")).is_err() {
        return true;
    }
    fresh.write(bytes);
    let cursor = fresh.cursor();
    fresh.write(&end(height, cursor));
    fresh.history_text().is_ok_and(|theirs| theirs == text)
}

#[cfg(test)]
mod tests;
