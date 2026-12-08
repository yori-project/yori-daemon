//! An owned libghostty-vt terminal handle with checked, typed accessors.
//! Everything `unsafe` about talking to the library's terminal lives here
//! and in `ffi`; the app's handles (render state, encoders) wrap their own
//! in `render`, `select` and `encode`.

mod format;
mod snapshot;

pub(crate) use format::{Format, Rows, extra};

use crate::ffi;
use anyhow::{Result, bail};
use std::cell::Cell;
use std::ffi::{c_int, c_void};
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicU64, Ordering};

/// Hands every terminal a serial of its own (see `Raw::serial`).
static SERIALS: AtomicU64 = AtomicU64::new(1);

/// An owned `GhosttyTerminal`, freed on drop.
///
/// Invariant: `ptr` is a live terminal created by the library and owned by
/// this value alone, so every method may pass it to the library.
pub(crate) struct Raw {
    ptr: NonNull<ffi::TerminalImpl>,
    /// Unique to this terminal in this process, never reused.
    serial: u64,
    /// Render-state updates made from this terminal so far. Each one
    /// consumes the terminal's dirty marks (render.h), so a render state
    /// that didn't make the latest one must rebuild from scratch.
    render_updates: Cell<u64>,
    /// Test hook: make the next resize fail without calling the library.
    #[cfg(test)]
    fail_resize: bool,
}

/// What a failed call means, for error messages.
fn describe(result: ffi::GhosttyResult) -> &'static str {
    match result {
        ffi::OUT_OF_MEMORY => "out of memory",
        ffi::INVALID_VALUE => "invalid value",
        ffi::OUT_OF_SPACE => "buffer too small",
        ffi::NO_VALUE => "no value",
        _ => "unexpected error",
    }
}

pub(crate) fn check(result: ffi::GhosttyResult, what: &str) -> Result<()> {
    if result == ffi::SUCCESS {
        Ok(())
    } else {
        bail!("{what}: libghostty-vt reported {} ({result})", describe(result))
    }
}

/// Copy a buffer the library allocated with its default allocator, then
/// free it.
///
/// # Safety
/// `ptr`/`len` must be a buffer returned by a `*_alloc` call with a NULL
/// allocator (or NULL with `len` 0), not yet freed.
pub(crate) unsafe fn take_buffer(ptr: *mut u8, len: usize) -> Vec<u8> {
    if ptr.is_null() {
        return Vec::new();
    }
    // SAFETY: the caller guarantees `ptr` points to `len` initialized bytes.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
    // SAFETY: allocated by the library's default allocator with this length.
    unsafe { ffi::ghostty_free(ptr::null(), ptr, len) };
    bytes
}

/// A borrowed string from the terminal, copied.
///
/// # Safety
/// `terminal` must be a live terminal handle, not being written to.
pub(crate) unsafe fn get_string(terminal: ffi::GhosttyTerminal, data: c_int) -> Option<Vec<u8>> {
    let mut s = ffi::GhosttyString { ptr: ptr::null(), len: 0 };
    // SAFETY: `data` is one of the string-valued keys (TITLE, PWD), whose
    // output type is `GhosttyString`.
    let result = unsafe { ffi::ghostty_terminal_get(terminal, data, (&raw mut s).cast()) };
    if result != ffi::SUCCESS || s.ptr.is_null() {
        return None;
    }
    // SAFETY: on success the library points `s` at `len` bytes it owns,
    // valid until the terminal next changes; we copy them at once.
    Some(unsafe { std::slice::from_raw_parts(s.ptr, s.len) }.to_vec())
}

/// A `uint16_t`-valued key (COLS, ROWS) of a terminal.
///
/// # Safety
/// `terminal` must be a live terminal handle, not being written to.
pub(crate) unsafe fn get_u16(terminal: ffi::GhosttyTerminal, data: c_int) -> Option<u16> {
    let mut out = 0u16;
    // SAFETY: the caller passes a live handle and a uint16_t-valued key.
    let result = unsafe { ffi::ghostty_terminal_get(terminal, data, (&raw mut out).cast()) };
    (result == ffi::SUCCESS).then_some(out)
}

impl Raw {
    pub fn new(cols: u16, rows: u16) -> Result<Self> {
        let mut ptr = ptr::null_mut();
        // SAFETY: a NULL allocator means the default one; `ptr` is a valid out pointer.
        check(unsafe { ffi::ghostty_terminal_new(ptr::null(), &mut ptr, cols, rows) }, "creating a terminal")?;
        Self::adopt(ptr)
    }

    /// Take ownership of a terminal the library just handed us.
    fn adopt(ptr: ffi::GhosttyTerminal) -> Result<Self> {
        match NonNull::new(ptr) {
            Some(ptr) => Ok(Raw {
                ptr,
                serial: SERIALS.fetch_add(1, Ordering::Relaxed),
                render_updates: Cell::new(0),
                #[cfg(test)]
                fail_resize: false,
            }),
            None => bail!("libghostty-vt returned no terminal"),
        }
    }

    /// The handle, for the app's modules. Callers keep the invariant's
    /// promise: no call that frees it, and writes only through `&mut self`.
    pub(crate) fn ptr(&self) -> ffi::GhosttyTerminal {
        self.ptr.as_ptr()
    }

    pub(crate) fn serial(&self) -> u64 {
        self.serial
    }

    /// How many render-state updates this terminal has had.
    pub(crate) fn render_updates(&self) -> u64 {
        self.render_updates.get()
    }

    /// Count a render-state update made from this terminal (inside a
    /// callback, where only the handle is at hand, the caller counts it).
    pub(crate) fn count_render_update(&self) {
        self.render_updates.set(self.render_updates.get().wrapping_add(1));
    }

    /// Update `state` from this terminal, consuming its dirty marks.
    ///
    /// # Safety
    /// `state` must be a live render state that nothing else is reading.
    pub(crate) unsafe fn update_render_state(&self, state: ffi::GhosttyRenderState) -> Result<()> {
        self.count_render_update();
        // SAFETY: live handle (invariant); `state` is live and ours (caller).
        check(unsafe { ffi::ghostty_render_state_update(state, self.ptr()) }, "updating a render state")
    }

    pub fn write(&mut self, bytes: &[u8]) {
        // SAFETY: live handle (invariant); `bytes` is a valid slice. The
        // library never fails on input, however malformed.
        unsafe { ffi::ghostty_terminal_vt_write(self.ptr(), bytes.as_ptr(), bytes.len()) }
    }

    /// After an error the terminal may be half-resized: the caller must
    /// [`abandon`](Raw::abandon) it.
    /// `cell_pixels` is a cell's size in device pixels where the screen
    /// answers size reports (0 where it doesn't know, which is allowed).
    pub fn resize(&mut self, cols: u16, rows: u16, cell_pixels: (u32, u32)) -> Result<()> {
        #[cfg(test)]
        if std::mem::take(&mut self.fail_resize) {
            check(ffi::OUT_OF_MEMORY, "resizing the terminal")?;
        }
        let (w, h) = cell_pixels;
        // SAFETY: live handle.
        check(unsafe { ffi::ghostty_terminal_resize(self.ptr(), cols, rows, w, h) }, "resizing the terminal")
    }

    /// The Kitty keyboard protocol flags of the active screen.
    pub fn kitty_keyboard_flags(&self) -> Option<u8> {
        // SAFETY: KITTY_KEYBOARD_FLAGS is `GhosttyKittyKeyFlags`, a uint8_t.
        unsafe { self.get::<u8>(ffi::DATA_KITTY_KEYBOARD_FLAGS) }
    }

    #[cfg(test)]
    pub fn fail_next_resize(&mut self) {
        self.fail_resize = true;
    }

    /// Give up a terminal the library left in an unknown state, without
    /// calling the library again, not even to free it: that could crash.
    /// Its memory is leaked.
    pub fn abandon(self) {
        std::mem::forget(self);
    }

    /// Set a pointer-valued option (userdata or a callback).
    pub fn set_ptr(&self, option: c_int, value: *const c_void, what: &str) -> Result<()> {
        // SAFETY: live handle; callers pass a value of the option's type
        // (userdata: any pointer; callbacks: an `EffectFn`).
        check(unsafe { ffi::ghostty_terminal_set(self.ptr(), option, value) }, what)
    }

    /// Set a `size_t*`-valued option; `None` passes NULL (no limit).
    pub fn set_usize(&self, option: c_int, value: Option<usize>, what: &str) -> Result<()> {
        let ptr: *const c_void = value.as_ref().map_or(ptr::null(), |v| ptr::from_ref(v).cast());
        // SAFETY: live handle; the option takes `size_t*` (or NULL), and the
        // value outlives the call.
        check(unsafe { ffi::ghostty_terminal_set(self.ptr(), option, ptr) }, what)
    }

    /// Read a value whose C output type is `T`.
    ///
    /// # Safety
    /// `T` must be exactly the documented output type of `data`.
    unsafe fn get<T: Default>(&self, data: c_int) -> Option<T> {
        let mut out = T::default();
        // SAFETY: live handle; the caller guarantees `T` matches `data`.
        let result = unsafe { ffi::ghostty_terminal_get(self.ptr(), data, (&raw mut out).cast()) };
        (result == ffi::SUCCESS).then_some(out)
    }

    /// For `uint16_t*` keys (COLS, ROWS, CURSOR_X, CURSOR_Y).
    pub fn get_u16(&self, data: c_int) -> Option<u16> {
        // SAFETY: callers pass only uint16_t-valued keys.
        unsafe { self.get::<u16>(data) }
    }

    /// For `bool*` keys (CURSOR_PENDING_WRAP, CURSOR_VISIBLE, VT_GROUND).
    pub fn get_bool(&self, data: c_int) -> Option<bool> {
        // SAFETY: callers pass only bool-valued keys.
        unsafe { self.get::<bool>(data) }
    }

    /// For `GhosttyColorRgb*` keys; `None` when no colour is set.
    pub fn get_rgb(&self, data: c_int) -> Option<ffi::GhosttyColorRgb> {
        // SAFETY: callers pass only colour-valued keys.
        unsafe { self.get::<ffi::GhosttyColorRgb>(data) }
    }

    /// For the `GhosttyColorRgb[256]*` palette keys.
    pub fn palette(&self, data: c_int) -> Option<[ffi::GhosttyColorRgb; 256]> {
        let mut out = [ffi::GhosttyColorRgb::default(); 256];
        // SAFETY: live handle; the palette keys write 256 colours into the array.
        let result = unsafe { ffi::ghostty_terminal_get(self.ptr(), data, out.as_mut_ptr().cast()) };
        (result == ffi::SUCCESS).then_some(out)
    }

    pub fn get_string(&self, data: c_int) -> Option<Vec<u8>> {
        // SAFETY: live handle, and `&self` means nothing is writing to it.
        unsafe { get_string(self.ptr(), data) }
    }

    pub fn scrollback_rows(&self) -> usize {
        // SAFETY: SCROLLBACK_ROWS is size_t-valued.
        unsafe { self.get::<usize>(ffi::DATA_SCROLLBACK_ROWS) }.unwrap_or(0)
    }

    pub fn active_screen(&self) -> Option<c_int> {
        // SAFETY: ACTIVE_SCREEN is `GhosttyTerminalScreen`, a C int enum.
        unsafe { self.get::<c_int>(ffi::DATA_ACTIVE_SCREEN) }
    }

    pub fn size(&self) -> (u16, u16) {
        (self.get_u16(ffi::DATA_COLS).unwrap_or(1), self.get_u16(ffi::DATA_ROWS).unwrap_or(1))
    }

    pub fn mode(&self, mode: ffi::GhosttyMode) -> bool {
        let mut config = ffi::GhosttyTerminalModeConfig { mode, value: false };
        // SAFETY: live handle; MODE reads into a `GhosttyTerminalModeConfig`
        // whose `mode` we set.
        let result = unsafe { ffi::ghostty_terminal_get(self.ptr(), ffi::DATA_MODE, (&raw mut config).cast()) };
        result == ffi::SUCCESS && config.value
    }

    /// Set a mode's bit without its side effects (no screen switch etc.).
    pub fn set_mode(&self, mode: ffi::GhosttyMode, value: bool) -> Result<()> {
        let config = ffi::GhosttyTerminalModeConfig { mode, value };
        // SAFETY: live handle; OPT_MODE takes a `GhosttyTerminalModeConfig*`
        // that outlives the call.
        check(
            unsafe { ffi::ghostty_terminal_set(self.ptr(), ffi::OPT_MODE, (&raw const config).cast()) },
            "setting a mode",
        )
    }

    pub(crate) fn grid_ref(&self, tag: c_int, x: u16, y: u32) -> Result<ffi::GhosttyGridRef> {
        let point = ffi::GhosttyPoint {
            tag,
            value: ffi::GhosttyPointValue { coordinate: ffi::GhosttyPointCoordinate { x, y } },
        };
        let mut out = ffi::GhosttyGridRef::sized();
        // SAFETY: live handle; `out` is a sized grid ref.
        check(unsafe { ffi::ghostty_terminal_grid_ref(self.ptr(), point, &mut out) }, "finding a cell")?;
        Ok(out)
    }

    /// The cursor's column and row on the visible screen.
    pub fn cursor(&self) -> (u16, u16) {
        (self.get_u16(ffi::DATA_CURSOR_X).unwrap_or(0), self.get_u16(ffi::DATA_CURSOR_Y).unwrap_or(0))
    }

    /// The bytes of the escape sequence (or UTF-8 character) the parser is
    /// in the middle of; empty at ground. `None` if they weren't kept (the
    /// sequence is longer than the tracking limit).
    pub fn continuation(&self) -> Option<Vec<u8>> {
        let (mut out, mut len) = (ptr::null_mut(), 0);
        // SAFETY: live handle; out pointers are valid.
        let result = unsafe { ffi::ghostty_terminal_continuation_alloc(self.ptr(), ptr::null(), &mut out, &mut len) };
        if result != ffi::SUCCESS {
            return None;
        }
        // SAFETY: returned by continuation_alloc with the default allocator.
        Some(unsafe { take_buffer(out, len) })
    }

    /// The cursor's shape and whether it blinks, as the program left them.
    ///
    /// Reads a render state of its own, which consumes the terminal's
    /// dirty marks. The update is counted, so the app's `RenderState`
    /// rebuilds in full after it.
    pub fn cursor_shape(&self) -> Option<(c_int, bool)> {
        let mut state = ptr::null_mut();
        // SAFETY: NULL allocator; valid out pointer.
        if unsafe { ffi::ghostty_render_state_new(ptr::null(), &mut state) } != ffi::SUCCESS || state.is_null() {
            return None;
        }
        let mut style: c_int = 0;
        let mut blinking = false;
        // SAFETY: `state` is live until freed below and only ours; the keys
        // write a C int enum and a bool respectively.
        let ok = unsafe {
            self.update_render_state(state).is_ok()
                && ffi::ghostty_render_state_get(state, ffi::RENDER_DATA_CURSOR_VISUAL_STYLE, (&raw mut style).cast())
                    == ffi::SUCCESS
                && ffi::ghostty_render_state_get(state, ffi::RENDER_DATA_CURSOR_BLINKING, (&raw mut blinking).cast())
                    == ffi::SUCCESS
        };
        // SAFETY: created above, freed once.
        unsafe { ffi::ghostty_render_state_free(state) };
        ok.then_some((style, blinking))
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        // SAFETY: we own the handle (invariant) and free it once.
        unsafe { ffi::ghostty_terminal_free(self.ptr()) }
    }
}
