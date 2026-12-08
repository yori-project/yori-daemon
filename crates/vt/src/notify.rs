//! Programs' own notifications: `OSC 9 ; <text>` and
//! `OSC 777 ; notify ; <title> ; <body>`, which libghostty-vt parses and
//! passes to one callback (`GHOSTTY_TERMINAL_OPT_DESKTOP_NOTIFICATION`).
//!
//! Off for a new screen. [`Screen::set_notifications`] turns it on (the
//! app's panes): each becomes an [`Event::Notify`](crate::Event::Notify),
//! its text as the program sent it (the app cleans and bounds it). The
//! daemon's screens never turn it on.
//!
//! `OSC 9 ; 4 ; …` is a progress report in some terminals, never a
//! notification: libghostty-vt passes a well-formed one to its progress
//! callback (not registered here), and one it can't read as progress
//! (`OSC 9 ; 4`, `OSC 9 ; 4 ; 5`) to this one as the text `4…`, which is
//! dropped here, so no form of it ever notifies.

use crate::raw::Raw;
use crate::{Event, Screen, UNUSABLE, ffi, sink};
use anyhow::{Context as _, Result};
use std::ffi::c_void;

impl Screen {
    /// Take programs' notifications (`OSC 9`, `OSC 777`) as
    /// [`Event::Notify`](crate::Event::Notify)s, or stop. Off for a new
    /// screen.
    pub fn set_notifications(&mut self, on: bool) -> Result<()> {
        // SAFETY: the sink is ours and alive; `&mut self` means no library
        // call (and so no callback) is running.
        unsafe { (*self.sink.as_ptr()).notifications = on };
        configure(self, self.raw.as_ref().context(UNUSABLE)?)
    }
}

/// Register (or take away) the callback on a terminal, as the screen's
/// sink says: on a new terminal, and on one rebuilt after a failure.
pub(crate) fn configure(screen: &Screen, raw: &Raw) -> Result<()> {
    // SAFETY: the sink is ours and alive; no callback runs during `configure`.
    let on = unsafe { (*screen.sink.as_ptr()).notifications };
    let callback: ffi::DesktopNotificationFn = on_notification;
    let ptr = if on { callback as *const c_void } else { std::ptr::null() };
    raw.set_ptr(ffi::OPT_DESKTOP_NOTIFICATION, ptr, "registering notifications")
}

/// Whether a notification without a title, `body`, is an `OSC 9 ; 4`
/// progress report libghostty-vt couldn't read as one.
pub(crate) fn is_progress(title: &str, body: &str) -> bool {
    title.is_empty() && (body == "4" || body.starts_with("4;"))
}

/// The text, copied (it lives only for the callback).
///
/// # Safety
/// `s` must be a string the library passed for the call now running.
unsafe fn text(s: &ffi::GhosttyString) -> String {
    if s.ptr.is_null() || s.len == 0 {
        return String::new();
    }
    // SAFETY: the library passes `len` bytes at `ptr`, valid for the call.
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(s.ptr, s.len) }).into_owned()
}

/// `GhosttyTerminalDesktopNotificationFn`.
unsafe extern "C" fn on_notification(
    _terminal: ffi::GhosttyTerminal,
    userdata: *mut c_void,
    notification: *const ffi::GhosttyTerminalDesktopNotification,
) {
    if notification.is_null() {
        return;
    }
    // SAFETY: the library passes a notification valid for the call.
    let notification = unsafe { &*notification };
    // SAFETY: the strings are the library's, valid for this call.
    let (title, body) = unsafe { (text(&notification.title), text(&notification.body)) };
    if is_progress(&title, &body) {
        return;
    }
    // SAFETY: called by the library with the userdata we registered.
    unsafe { sink(userdata) }.push(Event::Notify { title, body });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes(screen: &mut Screen) -> Vec<(String, String)> {
        screen
            .take_events()
            .into_iter()
            .filter_map(|e| match e {
                Event::Notify { title, body } => Some((title, body)),
                _ => None,
            })
            .collect()
    }

    fn pair(title: &str, body: &str) -> (String, String) {
        (title.to_string(), body.to_string())
    }

    #[test]
    fn osc_9_and_osc_777_become_notifications_once_turned_on() {
        let mut screen = Screen::new(80, 24).unwrap();
        screen.feed(b"\x1b]9;Build done\x1b\\");
        assert_eq!(notes(&mut screen), [], "off for a new screen");
        screen.set_notifications(true).unwrap();
        // OSC 9: its text, no title; split across writes, and ended by BEL.
        screen.feed(b"\x1b]9;Build ");
        screen.feed(b"done\x07");
        // OSC 777: its title and body.
        screen.feed(b"\x1b]777;notify;Tests;All 812 passed\x1b\\");
        assert_eq!(notes(&mut screen), [pair("", "Build done"), pair("Tests", "All 812 passed")]);
        screen.set_notifications(false).unwrap();
        screen.feed(b"\x1b]777;notify;Tests;Again\x1b\\");
        assert_eq!(notes(&mut screen), []);
    }

    #[test]
    fn a_progress_report_never_notifies_in_any_form() {
        let mut screen = Screen::new(80, 24).unwrap();
        screen.set_notifications(true).unwrap();
        for report in [
            &b"\x1b]9;4;1;50\x1b\\"[..],
            b"\x1b]9;4;0\x1b\\",
            b"\x1b]9;4;3\x07",
            // Forms libghostty-vt can't read as progress, which it hands on
            // as a notification's text.
            b"\x1b]9;4\x1b\\",
            b"\x1b]9;4;\x1b\\",
            b"\x1b]9;4;5\x1b\\",
            b"\x1b]9;4;5a\x07",
        ] {
            screen.feed(report);
            assert_eq!(notes(&mut screen), [], "{report:?}");
        }
        // Other text starting with 4 still notifies.
        screen.feed(b"\x1b]9;42 files changed\x1b\\");
        assert_eq!(notes(&mut screen), [pair("", "42 files changed")]);
    }

    #[test]
    fn a_screen_rebuilt_after_a_failure_keeps_taking_them() {
        let mut screen = Screen::new(80, 24).unwrap();
        screen.set_notifications(true).unwrap();
        screen.fail_next_resize();
        assert!(screen.resize(100, 30).is_err());
        screen.feed(b"\x1b]777;notify;After;the rebuild\x1b\\");
        assert_eq!(notes(&mut screen), [pair("After", "the rebuild")]);
    }
}
