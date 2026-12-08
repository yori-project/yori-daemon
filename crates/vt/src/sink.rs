//! The sink a screen registers with its terminal: what the library's
//! callbacks write while output is fed (the program's events, clipboard
//! reads, and the state the app's modules keep), until the screen takes it.

use crate::cwd::cwd_from_report;
use crate::raw::Raw;
use crate::{Event, MAX_PENDING_EVENTS, Screen, UNUSABLE, ffi, raw, render, reply};
use anyhow::{Context as _, Result};
use std::collections::VecDeque;
use std::ffi::c_void;

#[derive(Default)]
pub(crate) struct Sink {
    /// The app's render holds and default colours (`render.rs`).
    pub(crate) app: render::App,
    events: VecDeque<Event>,
    /// The screen counts clipboard reads ([`Screen::counting_clipboard_reads`]):
    /// its terminal, and any it is rebuilt with, has the callback.
    counting: bool,
    /// Clipboard reads asked for, on a screen that counts them.
    clipboard_reads: u64,
    /// Programs' clipboard writes become [`Event::ClipboardWrite`]s.
    pub(crate) clipboard_writes: bool,
    /// Answers to programs' queries, while the screen answers (`reply.rs`).
    pub(crate) replies: reply::Replies,
    /// The screen takes status reports and answers their query (`status.rs`).
    pub(crate) status: bool,
    /// Programs' notifications become [`Event::Notify`]s (`notify.rs`).
    pub(crate) notifications: bool,
}

impl Sink {
    pub(crate) fn push(&mut self, event: Event) {
        if self.events.len() >= MAX_PENDING_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }
}

impl Screen {
    /// A screen of `cols` × `rows` that counts the clipboard reads the
    /// output asks it for (OSC 52 with `?`, OSC 5522 reads) and answers
    /// none: for checking what bytes would make a real terminal do
    /// ([`clipboard`](crate::clipboard)). Nothing else counts them. It keeps counting if it
    /// is rebuilt after a failed resize.
    pub fn counting_clipboard_reads(cols: u16, rows: u16) -> Result<Self> {
        let screen = Screen::new(cols, rows)?;
        // SAFETY: the sink is ours and alive; no library call is running.
        unsafe { (*screen.sink.as_ptr()).counting = true };
        screen.configure(screen.raw.as_ref().context(UNUSABLE)?)?;
        Ok(screen)
    }

    /// How many clipboard reads a [`Screen::counting_clipboard_reads`]
    /// screen was asked for (0 on any other).
    pub fn clipboard_reads(&self) -> u64 {
        // SAFETY: the sink is ours and alive until drop; `&self` means no
        // `feed` (and so no callback writing to it) is running.
        unsafe { (*self.sink.as_ptr()).clipboard_reads }
    }

    /// Take what the program told the terminal since the last call.
    pub fn take_events(&mut self) -> Vec<Event> {
        // SAFETY: the sink is ours and alive until drop; `&mut self` means no
        // library call (and so no callback) is running.
        let sink = unsafe { &mut *self.sink.as_ptr() };
        sink.events.drain(..).collect()
    }
}

/// Register the sink's own callbacks on a terminal: the bell, the title and
/// the working directory, and clipboard reads on a screen that counts them.
pub(super) fn register_callbacks(screen: &Screen, raw: &Raw) -> Result<()> {
    let callbacks: [(_, ffi::EffectFn); 3] =
        [(ffi::OPT_BELL, on_bell), (ffi::OPT_TITLE_CHANGED, on_title), (ffi::OPT_PWD_CHANGED, on_cwd)];
    for (option, callback) in callbacks {
        raw.set_ptr(option, callback as *const c_void, "registering a callback")?;
    }
    // SAFETY: the sink is ours and alive; no callback runs during `configure`.
    if unsafe { (*screen.sink.as_ptr()).counting } {
        let callback: ffi::ClipboardReadFn = on_clipboard_read;
        raw.set_ptr(ffi::OPT_CLIPBOARD_READ, callback as *const c_void, "counting clipboard reads")?;
    }
    Ok(())
}

/// The sink registered with a terminal, from a callback's userdata.
///
/// # Safety
/// `userdata` must be the sink pointer `Screen::configure` registered, and
/// no other reference to that sink may be live. Callbacks run only inside
/// `ghostty_terminal_vt_write` and (the render hold's, as a resize ends
/// it) `ghostty_terminal_resize`, which the screen calls only through
/// `&mut self` (`feed`, `resize` and the size restore after a column
/// switch), with no reference to the sink held across the call, so that
/// holds.
pub(crate) unsafe fn sink<'a>(userdata: *mut c_void) -> &'a mut Sink {
    // SAFETY: guaranteed by the caller, see above.
    unsafe { &mut *userdata.cast::<Sink>() }
}

unsafe extern "C" fn on_clipboard_read(_terminal: ffi::GhosttyTerminal, userdata: *mut c_void, _read: *const c_void) {
    // SAFETY: called by the library with the userdata we registered.
    // Returning without replying answers the program with nothing.
    unsafe { sink(userdata) }.clipboard_reads += 1;
}

unsafe extern "C" fn on_bell(_terminal: ffi::GhosttyTerminal, userdata: *mut c_void) {
    // SAFETY: called by the library with the userdata we registered.
    unsafe { sink(userdata) }.push(Event::Bell);
}

unsafe extern "C" fn on_title(terminal: ffi::GhosttyTerminal, userdata: *mut c_void) {
    // SAFETY: the library passes its live terminal handle; reading data in a
    // callback is allowed (only writing to the terminal isn't).
    let title = unsafe { raw::get_string(terminal, ffi::DATA_TITLE) }.unwrap_or_default();
    // SAFETY: called by the library with the userdata we registered.
    unsafe { sink(userdata) }.push(Event::Title(String::from_utf8_lossy(&title).into_owned()));
}

unsafe extern "C" fn on_cwd(terminal: ffi::GhosttyTerminal, userdata: *mut c_void) {
    // SAFETY: as in `on_title`.
    let cwd = unsafe { raw::get_string(terminal, ffi::DATA_PWD) }.unwrap_or_default();
    // SAFETY: called by the library with the userdata we registered.
    unsafe { sink(userdata) }.push(Event::Cwd(cwd_from_report(&cwd)));
}
