//! A pane's own view of its screen: scrolling it through the scrollback,
//! where it is, and the hyperlinks in it.

use crate::Screen;
use crate::ffi;
use std::ptr;

/// Where to scroll a pane's own view of its screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scroll {
    /// The oldest line of scrollback.
    Top,
    /// The live screen, following output again.
    Bottom,
    /// By some rows: up is negative.
    Rows(isize),
    /// By some shell prompts, as the shell marked them (OSC 133): back is
    /// negative. Without marks, or with no prompt that way, nothing moves.
    Prompts(isize),
}

/// A pane's view into its screen and scrollback, in rows: for a scrollbar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scrollbar {
    /// Scrollback and screen together.
    pub total: u64,
    /// The first row shown, from the top of the scrollback.
    pub offset: u64,
    /// Rows shown.
    pub len: u64,
}

impl Screen {
    /// Scroll this screen's view (the viewport a [`RenderState`](super::RenderState) shows)
    /// through its scrollback. Output doesn't move a view that is scrolled
    /// up; [`Scroll::Bottom`] follows it again. [`Screen::rows`] and the
    /// cursor are always the live screen's, wherever the view is.
    pub fn scroll_viewport(&mut self, to: Scroll) {
        let Some(raw) = self.raw.as_mut() else { return };
        let behavior = match to {
            Scroll::Top => ffi::GhosttyTerminalScrollViewport {
                tag: ffi::SCROLL_VIEWPORT_TOP,
                value: ffi::GhosttyTerminalScrollViewportValue { _padding: [0; 2] },
            },
            Scroll::Bottom => ffi::GhosttyTerminalScrollViewport {
                tag: ffi::SCROLL_VIEWPORT_BOTTOM,
                value: ffi::GhosttyTerminalScrollViewportValue { _padding: [0; 2] },
            },
            Scroll::Rows(delta) => {
                let mut value = ffi::GhosttyTerminalScrollViewportValue { _padding: [0; 2] };
                value.delta = delta;
                ffi::GhosttyTerminalScrollViewport { tag: ffi::SCROLL_VIEWPORT_DELTA, value }
            }
            Scroll::Prompts(delta) => {
                let mut value = ffi::GhosttyTerminalScrollViewportValue { _padding: [0; 2] };
                value.delta_prompt = delta;
                ffi::GhosttyTerminalScrollViewport { tag: ffi::SCROLL_VIEWPORT_DELTA_PROMPT, value }
            }
        };
        // SAFETY: live handle, written through `&mut`; the library clamps
        // any delta.
        unsafe { ffi::ghostty_terminal_scroll_viewport(raw.ptr(), behavior) }
    }

    /// Where the view is in the scrollback.
    pub fn scrollbar(&self) -> Scrollbar {
        let Some(raw) = self.raw.as_ref() else { return Scrollbar::default() };
        let mut out = ffi::GhosttyTerminalScrollbar::default();
        // SAFETY: live handle; SCROLLBAR writes a `GhosttyTerminalScrollbar`.
        let result = unsafe { ffi::ghostty_terminal_get(raw.ptr(), ffi::DATA_SCROLLBAR, (&raw mut out).cast()) };
        if result != ffi::SUCCESS {
            return Scrollbar::default();
        }
        Scrollbar { total: out.total, offset: out.offset, len: out.len }
    }

    /// Whether the view is on the live screen, following output.
    pub fn viewport_at_bottom(&self) -> bool {
        self.raw.as_ref().and_then(|raw| raw.get_bool(ffi::DATA_VIEWPORT_ACTIVE)).unwrap_or(true)
    }

    /// The hyperlink (OSC 8) of the cell at `(col, row)` of the view, if it
    /// has one: the cells a [`RenderState`](super::RenderState) marks with
    /// [`Cell::hyperlink`](super::Cell::hyperlink). Read from the screen as it is now.
    pub fn hyperlink_at(&self, col: u16, row: u16) -> Option<String> {
        let raw = self.raw.as_ref()?;
        let grid = raw.grid_ref(ffi::POINT_TAG_VIEWPORT, col, u32::from(row)).ok()?;
        let mut len = 0;
        // SAFETY: a fresh grid ref of this terminal, unchanged since; a NULL
        // buffer asks for the length.
        let result = unsafe { ffi::ghostty_grid_ref_hyperlink_uri(&grid, ptr::null_mut(), 0, &mut len) };
        if len == 0 || (result != ffi::SUCCESS && result != ffi::OUT_OF_SPACE) {
            return None;
        }
        let mut uri = vec![0u8; len];
        // SAFETY: as above, with a buffer of `len` bytes.
        let result = unsafe { ffi::ghostty_grid_ref_hyperlink_uri(&grid, uri.as_mut_ptr(), uri.len(), &mut len) };
        if result != ffi::SUCCESS {
            return None;
        }
        uri.truncate(len);
        Some(String::from_utf8_lossy(&uri).into_owned())
    }
}
