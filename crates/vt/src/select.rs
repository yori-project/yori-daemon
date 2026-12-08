//! A pane's own selection (drag, double-click a word,
//! triple-click a line, ⌘A, ⌘C). It lives in the pane's screen, so it
//! follows the text as output scrolls it, and a [`crate::RenderState`]
//! shows it ([`crate::Row::selection`], [`crate::Cell::selected`]). Each
//! client's selection is its own: it never reaches the daemon.
//!
//! Positions are `(col, row)` in the view (the viewport a render state
//! shows), as the app hit-tests them.

use crate::ffi;
use crate::raw::{Raw, check, take_buffer};
use crate::{Screen, UNUSABLE};
use anyhow::{Context as _, Result};
use std::ptr;

impl Raw {
    fn viewport_ref(&self, (col, row): (u16, u16)) -> Result<ffi::GhosttyGridRef> {
        self.grid_ref(ffi::POINT_TAG_VIEWPORT, col, u32::from(row))
    }

    /// Install `selection` (a fresh snapshot of this terminal) as its own,
    /// or clear it with `None`.
    fn set_selection(&mut self, selection: Option<&ffi::GhosttySelection>) -> Result<()> {
        let value = selection.map_or(ptr::null(), |s| ptr::from_ref(s).cast());
        // SAFETY: live handle, written through `&mut`; SELECTION takes a
        // `GhosttySelection*` whose refs are fresh (nothing changed the
        // terminal since they were made), copied at once; NULL clears.
        check(unsafe { ffi::ghostty_terminal_set(self.ptr(), ffi::OPT_SELECTION, value) }, "selecting")
    }
}

fn empty_selection() -> ffi::GhosttySelection {
    ffi::GhosttySelection {
        size: size_of::<ffi::GhosttySelection>(),
        start: ffi::GhosttyGridRef::sized(),
        end: ffi::GhosttyGridRef::sized(),
        rectangle: false,
    }
}

impl Screen {
    /// Select from `from` to `to`, both included, in either order: as a
    /// drag does. `rectangle` selects a block instead of running lines.
    /// A position outside the view is an error.
    pub fn select(&mut self, from: (u16, u16), to: (u16, u16), rectangle: bool) -> Result<()> {
        let raw = self.raw.as_mut().context(UNUSABLE)?;
        let selection = ffi::GhosttySelection {
            size: size_of::<ffi::GhosttySelection>(),
            start: raw.viewport_ref(from)?,
            end: raw.viewport_ref(to)?,
            rectangle,
        };
        raw.set_selection(Some(&selection))
    }

    /// Select the word at `at` (a double-click), by libghostty-vt's word
    /// boundaries. `false` if there's no word there (nothing changes).
    pub fn select_word(&mut self, at: (u16, u16)) -> Result<bool> {
        let raw = self.raw.as_mut().context(UNUSABLE)?;
        let options = ffi::GhosttyTerminalSelectWordOptions {
            size: size_of::<ffi::GhosttyTerminalSelectWordOptions>(),
            r#ref: raw.viewport_ref(at)?,
            boundary_codepoints: ptr::null(),
            boundary_codepoints_len: 0,
        };
        let mut out = empty_selection();
        // SAFETY: live handle; sized options with a fresh ref and the
        // library's own boundaries; `out` is a sized selection.
        let result = unsafe { ffi::ghostty_terminal_select_word(raw.ptr(), &options, &mut out) };
        install(raw, result, &out, "selecting a word")
    }

    /// Select the line at `at` (a triple-click): the whole soft-wrapped
    /// line, without its leading and trailing blanks. `false` if it's blank.
    pub fn select_line(&mut self, at: (u16, u16)) -> Result<bool> {
        let raw = self.raw.as_mut().context(UNUSABLE)?;
        let options = ffi::GhosttyTerminalSelectLineOptions {
            size: size_of::<ffi::GhosttyTerminalSelectLineOptions>(),
            r#ref: raw.viewport_ref(at)?,
            whitespace: ptr::null(),
            whitespace_len: 0,
            semantic_prompt_boundary: false,
        };
        let mut out = empty_selection();
        // SAFETY: as in `select_word`.
        let result = unsafe { ffi::ghostty_terminal_select_line(raw.ptr(), &options, &mut out) };
        install(raw, result, &out, "selecting a line")
    }

    /// Select the screen and its scrollback (⌘A). `false` if it's empty.
    pub fn select_all(&mut self) -> Result<bool> {
        let raw = self.raw.as_mut().context(UNUSABLE)?;
        let mut out = empty_selection();
        // SAFETY: live handle; `out` is a sized selection.
        let result = unsafe { ffi::ghostty_terminal_select_all(raw.ptr(), &mut out) };
        install(raw, result, &out, "selecting everything")
    }

    /// Clear the selection.
    pub fn clear_selection(&mut self) {
        if let Some(raw) = self.raw.as_mut() {
            // Clearing can't fail (a NULL value for a known option).
            let _ = raw.set_selection(None);
        }
    }

    /// The selected text as plain text, soft wraps joined and trailing
    /// blanks trimmed, for the clipboard (⌘C); `None` with no selection.
    pub fn selection_text(&self) -> Option<String> {
        let raw = self.raw.as_ref()?;
        let options = ffi::GhosttyTerminalSelectionFormatOptions {
            size: size_of::<ffi::GhosttyTerminalSelectionFormatOptions>(),
            emit: ffi::FORMAT_PLAIN,
            unwrap: true,
            trim: true,
            selection: ptr::null(),
        };
        let (mut out, mut len) = (ptr::null_mut(), 0);
        // SAFETY: live handle; sized options naming the terminal's own
        // selection; out pointers are valid.
        let result = unsafe {
            ffi::ghostty_terminal_selection_format_alloc(raw.ptr(), ptr::null(), options, &mut out, &mut len)
        };
        if result != ffi::SUCCESS {
            return None;
        }
        // SAFETY: returned by format_alloc with the default allocator.
        let bytes = unsafe { take_buffer(out, len) };
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// Install a selection one of the `select_*` calls derived.
fn install(raw: &mut Raw, result: ffi::GhosttyResult, selection: &ffi::GhosttySelection, what: &str) -> Result<bool> {
    if result == ffi::NO_VALUE {
        return Ok(false);
    }
    check(result, what)?;
    raw.set_selection(Some(selection))?;
    Ok(true)
}
