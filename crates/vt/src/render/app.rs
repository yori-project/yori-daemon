//! What the app keeps in a screen's sink: synchronized output (the
//! program's render holds) and the pane's default colours and cursor, set
//! up again on a terminal the screen is rebuilt with.

use super::colors::{DefaultColors, Rgb};
use super::cursor::CursorShape;
use super::handle::Handle;
use crate::Screen;
use crate::ffi;
use crate::raw::{Raw, check};
use anyhow::{Context as _, Result};
use std::ffi::{c_int, c_void};
use std::ptr;
use std::time::Instant;

/// What the app keeps in a screen's sink: hold tracking and default
/// colours. Both are set up again on a terminal the screen is rebuilt
/// with (`Screen::configure` calls [`configure`]).
#[derive(Default)]
pub(crate) struct App {
    /// [`Screen::set_render_holds`] was turned on.
    holds: bool,
    /// Since when the program has held the frame (mode 2026).
    held: Option<Instant>,
    /// The frame captured when the latest hold began, not yet taken by a
    /// render state.
    pub(super) frame: Option<Handle>,
    /// Render-state updates made inside the hold callback (where only the
    /// terminal's handle is at hand), on top of `Raw::render_updates`.
    pub(super) captures: u64,
    colors: Option<DefaultColors>,
    /// The default cursor's shape and blink ([`Screen::set_default_cursor`]).
    cursor: Option<(CursorShape, bool)>,
    /// A render state has drawn this screen (so [`note_output`] looks).
    pub(super) rendered: bool,
    /// Output since the last update may have joined a zero-width
    /// character to a cell without marking its row (see [`note_output`]).
    pub(super) unmarked_join: bool,
}

/// Look out for a libghostty-vt gap before `bytes` are written: with
/// grapheme clustering (mode 2027) off, a zero-width character (a
/// combining mark, a joiner) joins the cell before the cursor without
/// marking its row dirty, so a render state that drew the cell before
/// would keep showing it without the mark (a Thai tone mark echoed by
/// itself, say). If `bytes` may hold one, the next [`RenderState::update`](super::RenderState::update)
/// rebuilds in full. Only on screens a render state has drawn.
///
/// Conservative: any zero-width character counts, whatever mode 2027 is
/// in (the same write can turn it off before the character, or a soft
/// reset can), and so does a write that starts mid-character. That is
/// still one bounded rebuild per update.
pub(crate) fn note_output(screen: &mut Screen, bytes: &[u8]) {
    let app = screen.app();
    if !app.rendered || app.unmarked_join || bytes.is_ascii() {
        return;
    }
    let starts_mid_character = bytes.first().is_some_and(|&b| (0x80..0xc0).contains(&b));
    let zero_width = |c: char| {
        // SAFETY: a pure table lookup.
        c >= '\u{300}' && unsafe { ffi::ghostty_unicode_codepoint_width(u32::from(c)) } == 0
    };
    if starts_mid_character || bytes.utf8_chunks().any(|chunk| chunk.valid().chars().any(zero_width)) {
        screen.app_mut().unmarked_join = true;
    }
}

/// Register the app's callback and colours on a terminal.
pub(crate) fn configure(screen: &Screen, raw: &Raw) -> Result<()> {
    // SAFETY: the sink is ours and alive; no callback runs during `configure`.
    let app = unsafe { &mut (*screen.sink.as_ptr()).app };
    app.held = None;
    app.frame = None;
    if app.holds {
        let callback: ffi::RenderHoldFn = on_render_hold;
        raw.set_ptr(ffi::OPT_RENDER_HOLD, callback as *const c_void, "registering the render hold")?;
    }
    if let Some(colors) = &app.colors {
        set_colors(raw, colors)?;
    }
    if let Some((shape, blink)) = app.cursor {
        set_cursor(raw, shape, blink)?;
    }
    Ok(())
}

fn set_cursor(raw: &Raw, shape: CursorShape, blink: bool) -> Result<()> {
    let style: c_int = match shape {
        CursorShape::Bar => ffi::TERMINAL_CURSOR_BAR,
        CursorShape::Block => ffi::TERMINAL_CURSOR_BLOCK,
        CursorShape::Underline => ffi::TERMINAL_CURSOR_UNDERLINE,
        CursorShape::BlockHollow => ffi::TERMINAL_CURSOR_BLOCK_HOLLOW,
    };
    // SAFETY: live handle; DEFAULT_CURSOR_STYLE takes a
    // `GhosttyTerminalCursorStyle*` (a C int enum), alive for the call.
    check(
        unsafe { ffi::ghostty_terminal_set(raw.ptr(), ffi::OPT_DEFAULT_CURSOR_STYLE, ptr::from_ref(&style).cast()) },
        "setting the default cursor style",
    )?;
    // SAFETY: as above; DEFAULT_CURSOR_BLINK takes a `bool*`.
    check(
        unsafe { ffi::ghostty_terminal_set(raw.ptr(), ffi::OPT_DEFAULT_CURSOR_BLINK, ptr::from_ref(&blink).cast()) },
        "setting the default cursor blink",
    )
}

fn set_colors(raw: &Raw, colors: &DefaultColors) -> Result<()> {
    let one = |option, c: Option<Rgb>| {
        let c = c.map(ffi::GhosttyColorRgb::from);
        let value: *const c_void = c.as_ref().map_or(ptr::null(), |c| ptr::from_ref(c).cast());
        // SAFETY: live handle; the colour options take a `GhosttyColorRgb*`
        // (NULL clears), alive for the call.
        check(unsafe { ffi::ghostty_terminal_set(raw.ptr(), option, value) }, "setting a default colour")
    };
    one(ffi::OPT_COLOR_FOREGROUND, colors.foreground)?;
    one(ffi::OPT_COLOR_BACKGROUND, colors.background)?;
    one(ffi::OPT_COLOR_CURSOR, colors.cursor)?;
    let palette = colors.palette.map(|p| p.map(ffi::GhosttyColorRgb::from));
    let value: *const c_void = palette.as_ref().map_or(ptr::null(), |p| p.as_ptr().cast());
    // SAFETY: live handle; PALETTE takes 256 colours (NULL resets), alive
    // for the call.
    check(unsafe { ffi::ghostty_terminal_set(raw.ptr(), ffi::OPT_COLOR_PALETTE, value) }, "setting the palette")
}

/// `GhosttyTerminalRenderHoldFn`: a program began or ended a hold.
unsafe extern "C" fn on_render_hold(terminal: ffi::GhosttyTerminal, userdata: *mut c_void, held: bool) {
    // SAFETY: called by the library with the userdata we registered, from
    // inside `ghostty_terminal_vt_write` (a hold begins or ends) or
    // `ghostty_terminal_resize` (a resize ends it), which the screen calls
    // only through `&mut self` (see `crate::sink`).
    let app = &mut unsafe { crate::sink(userdata) }.app;
    if !held {
        app.held = None;
        return;
    }
    app.held = Some(Instant::now());
    // The frame the program wants left on screen is the terminal as it is
    // now, before anything after the hold's start is processed. A fresh
    // state, since the terminal's dirty marks were consumed elsewhere.
    let Ok(frame) = Handle::new() else { return };
    app.captures = app.captures.wrapping_add(1);
    // SAFETY: the library passes its live terminal; updating a render state
    // inside the callback is what render.h asks for. The state is ours.
    if unsafe { ffi::ghostty_render_state_update(frame.ptr(), terminal) } == ffi::SUCCESS {
        app.frame = Some(frame);
    }
}

impl Screen {
    pub(super) fn app(&self) -> &App {
        // SAFETY: the sink is ours and alive until drop; `&self` means no
        // `feed` (and so no callback writing to it) is running.
        unsafe { &(*self.sink.as_ptr()).app }
    }

    pub(super) fn app_mut(&mut self) -> &mut App {
        // SAFETY: as above, and `&mut self` means nothing else is reading it.
        unsafe { &mut (*self.sink.as_ptr()).app }
    }

    /// Follow synchronized output (mode 2026) for a [`RenderState`](super::RenderState): while
    /// a program holds the frame, [`RenderState::update`](super::RenderState::update) keeps showing the
    /// frame from when the hold began. Off by default (the daemon has no
    /// use for it); the app turns it on for every pane.
    pub fn set_render_holds(&mut self, on: bool) -> Result<()> {
        self.app_mut().holds = on;
        let raw = self.raw.as_ref().context(crate::UNUSABLE)?;
        let callback: Option<ffi::RenderHoldFn> = on.then_some(on_render_hold as ffi::RenderHoldFn);
        let value: *const c_void = callback.map_or(ptr::null(), |f| f as *const c_void);
        raw.set_ptr(ffi::OPT_RENDER_HOLD, value, "registering the render hold")?;
        if !on {
            let app = self.app_mut();
            app.held = None;
            app.frame = None;
        }
        Ok(())
    }

    /// Since when a program has held the frame, with
    /// [`Screen::set_render_holds`] on. The app ends a hold that lasts too
    /// long (1 s) with [`Screen::end_render_hold`].
    pub fn render_hold(&self) -> Option<Instant> {
        self.app().held
    }

    /// End a program's hold on the frame (as if it had reset mode 2026),
    /// so the next [`RenderState::update`](super::RenderState::update) shows the screen as it is.
    pub fn end_render_hold(&mut self) {
        if let Some(raw) = self.raw.as_ref() {
            // A known mode and value: it can't fail, and if it did the
            // program would only hold the frame until it ends the hold.
            let _ = raw.set_mode(ffi::MODE_SYNC_OUTPUT, false);
        }
        let app = self.app_mut();
        app.held = None;
        app.frame = None;
    }

    /// Set the pane's default colours and palette (its theme). Kept if the
    /// screen is rebuilt.
    pub fn set_default_colors(&mut self, colors: &DefaultColors) -> Result<()> {
        self.app_mut().colors = Some(colors.clone());
        set_colors(self.raw.as_ref().context(crate::UNUSABLE)?, colors)
    }

    /// Set the cursor's default shape and whether it blinks (the person's
    /// setting): what the screen shows until a program sets its own
    /// (DECSCUSR), and what a program's reset (`CSI 0 q`) or a full reset
    /// goes back to. A shape a program has set is left alone. Kept if the
    /// screen is rebuilt.
    pub fn set_default_cursor(&mut self, shape: CursorShape, blink: bool) -> Result<()> {
        self.app_mut().cursor = Some((shape, blink));
        set_cursor(self.raw.as_ref().context(crate::UNUSABLE)?, shape, blink)
    }
}
