//! Running libghostty-vt's formatter over a terminal's rows, as plain text
//! or escape sequences.

use super::{Raw, check, take_buffer};
use crate::ffi;
use anyhow::{Context as _, Result, bail};
use std::ffi::c_int;
use std::ptr;

/// Formatter settings.
#[derive(Clone, Copy)]
pub(crate) struct Format {
    pub emit: c_int,
    pub unwrap: bool,
    pub trim: bool,
    pub extra: ffi::GhosttyFormatterTerminalExtra,
}

impl Format {
    /// Text only: no screen state at all.
    pub fn text(emit: c_int) -> Self {
        Format { emit, unwrap: false, trim: true, extra: extra(false) }
    }
}

/// Formatter extras, all on or all off (the palette and the working
/// directory are always left to the caller, see `redraw.rs`).
pub(crate) fn extra(on: bool) -> ffi::GhosttyFormatterTerminalExtra {
    ffi::GhosttyFormatterTerminalExtra {
        size: size_of::<ffi::GhosttyFormatterTerminalExtra>(),
        palette: false,
        modes: on,
        scrolling_region: on,
        tabstops: on,
        pwd: false,
        keyboard: on,
        screen: ffi::GhosttyFormatterScreenExtra {
            size: size_of::<ffi::GhosttyFormatterScreenExtra>(),
            cursor: on,
            style: on,
            hyperlink: on,
            protection: on,
            kitty_keyboard: on,
            charsets: on,
        },
    }
}

/// Which rows a formatter covers.
#[derive(Clone, Copy)]
pub(crate) enum Rows {
    /// The visible screen (the active area).
    Active,
    /// The `n` scrollback rows above it.
    History(usize),
    /// The last `n` of the scrollback's rows, the ones just above the
    /// visible screen.
    LastHistory(usize),
}

/// Where some rows are: the point space (`GhosttyPointTag`) and the first
/// and last row in it, both included.
struct Span {
    tag: c_int,
    first: u32,
    last: u32,
}

impl Raw {
    fn selection(&self, rows: Rows) -> Result<ffi::GhosttySelection> {
        let (cols, active_rows) = self.size();
        let span = self.span(rows, active_rows)?;
        Ok(ffi::GhosttySelection {
            size: size_of::<ffi::GhosttySelection>(),
            start: self.grid_ref(span.tag, 0, span.first)?,
            end: self.grid_ref(span.tag, cols - 1, span.last)?,
            rectangle: false,
        })
    }

    /// Where `rows` are, on a screen of `active_rows` rows.
    fn span(&self, rows: Rows, active_rows: u16) -> Result<Span> {
        match rows {
            Rows::Active => Ok(Span { tag: ffi::POINT_TAG_ACTIVE, first: 0, last: u32::from(active_rows) - 1 }),
            Rows::History(0) | Rows::LastHistory(0) => bail!("no scrollback"),
            Rows::History(n) => {
                Ok(Span { tag: ffi::POINT_TAG_HISTORY, first: 0, last: u32::try_from(n - 1).unwrap_or(u32::MAX) })
            }
            Rows::LastHistory(n) => self.last_history_span(n),
        }
    }

    /// Where the last `n` (at least one) of the scrollback's rows are.
    fn last_history_span(&self, n: usize) -> Result<Span> {
        let total = self.scrollback_rows();
        if n > total {
            bail!("{n} rows of scrollback asked for, {total} kept");
        }
        let first = u32::try_from(total - n).context("too much scrollback")?;
        let last = u32::try_from(total - 1).context("too much scrollback")?;
        Ok(Span { tag: ffi::POINT_TAG_HISTORY, first, last })
    }

    /// Run the formatter over `rows`.
    pub fn format(&self, format: Format, rows: Rows) -> Result<Vec<u8>> {
        // The grid refs inside are valid until the terminal changes, which
        // can't happen before this function returns.
        let selection = self.selection(rows)?;
        let options = ffi::GhosttyFormatterTerminalOptions {
            size: size_of::<ffi::GhosttyFormatterTerminalOptions>(),
            emit: format.emit,
            unwrap: format.unwrap,
            trim: format.trim,
            extra: format.extra,
            selection: &selection,
        };
        let mut formatter = ptr::null_mut();
        // SAFETY: live handle, sized options, and a selection that outlives
        // the formatter (freed below).
        check(
            unsafe { ffi::ghostty_formatter_terminal_new(ptr::null(), &mut formatter, self.ptr(), options) },
            "creating a formatter",
        )?;
        let (mut out, mut len) = (ptr::null_mut(), 0);
        // SAFETY: the formatter was just created; out pointers are valid.
        let result = unsafe { ffi::ghostty_formatter_format_alloc(formatter, ptr::null(), &mut out, &mut len) };
        // SAFETY: created above, freed once.
        unsafe { ffi::ghostty_formatter_free(formatter) };
        check(result, "formatting the screen")?;
        // SAFETY: returned by format_alloc with the default allocator.
        Ok(unsafe { take_buffer(out, len) })
    }

    /// The visible rows as plain text, one string per row (the formatter
    /// leaves out trailing blank rows).
    pub fn active_text(&self) -> Result<Vec<String>> {
        Ok(lines(&self.format(Format::text(ffi::FORMAT_PLAIN), Rows::Active)?))
    }

    pub fn history_text(&self) -> Result<Vec<String>> {
        let n = self.scrollback_rows();
        if n == 0 {
            return Ok(Vec::new());
        }
        let mut lines = lines(&self.format(Format::text(ffi::FORMAT_PLAIN), Rows::History(n))?);
        lines.resize(n, String::new());
        Ok(lines)
    }

    /// The newest `n` scrollback rows as plain text, one string per row.
    pub fn last_history_text(&self, n: usize) -> Result<Vec<String>> {
        if n == 0 {
            return Ok(Vec::new());
        }
        let mut lines = lines(&self.format(Format::text(ffi::FORMAT_PLAIN), Rows::LastHistory(n))?);
        lines.resize(n, String::new());
        Ok(lines)
    }

    /// The visible rows as plain text with soft wraps joined: one string
    /// per line the program wrote.
    pub fn active_unwrapped(&self) -> Result<Vec<String>> {
        let format = Format { unwrap: true, ..Format::text(ffi::FORMAT_PLAIN) };
        Ok(lines(&self.format(format, Rows::Active)?))
    }

    /// The newest `n` scrollback rows as plain text with soft wraps joined.
    pub fn last_history_unwrapped(&self, n: usize) -> Result<Vec<String>> {
        if n == 0 {
            return Ok(Vec::new());
        }
        let format = Format { unwrap: true, ..Format::text(ffi::FORMAT_PLAIN) };
        Ok(lines(&self.format(format, Rows::LastHistory(n))?))
    }

    pub fn active_styled(&self) -> Result<Vec<u8>> {
        self.format(Format::text(ffi::FORMAT_VT), Rows::Active)
    }
}

/// Split formatter text into rows, trailing blanks trimmed.
fn lines(text: &[u8]) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    String::from_utf8_lossy(text)
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).trim_end_matches(' ').to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn more_scrollback_than_is_kept_is_refused() {
        let mut raw = Raw::new(10, 2).unwrap();
        raw.write(b"one\r\ntwo\r\nthree\r\nfour");
        assert_eq!(raw.scrollback_rows(), 2);
        assert_eq!(raw.last_history_text(2).unwrap(), ["one", "two"]);
        let refused = raw.last_history_text(3).unwrap_err();
        assert_eq!(refused.to_string(), "3 rows of scrollback asked for, 2 kept");
    }
}
