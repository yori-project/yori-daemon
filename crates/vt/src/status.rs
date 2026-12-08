//! Programs' status reports (the Program Status Protocol, `OSC 7501`;
//! agents.md): what a program says it is doing (idle, working,
//! done, blocked, failed), each report about one record (`id`, empty for
//! the program's own).
//!
//! Off for a new screen. [`Screen::set_status_reports`] turns it on (the
//! daemon's screens): each valid report becomes an
//! [`Event::Status`](crate::Event::Status), and libghostty-vt answers a
//! program's query (`ESC ] 7501 ; ? ST`) with its own fixed reply, which
//! waits for [`Screen::take_replies`] even on a screen that answers
//! nothing else. The app's screens never turn it on, so they never answer
//! the query: only the daemon does.
//!
//! Each report carries what the program said: its state, what a blocked
//! program needs, the record's id, the program's name, and its `title`,
//! `msg` (decoded from base64 by libghostty-vt; text that doesn't decode
//! comes empty) and `progress`. What a daemon keeps of them is its
//! own business.

use crate::raw::Raw;
use crate::{Event, Screen, UNUSABLE, ffi, sink};
use anyhow::{Context as _, Result};
use std::ffi::c_void;

/// How libghostty-vt's answer to the query starts: the only answer a
/// screen that answers nothing else lets through, while it takes reports.
pub(crate) const QUERY_ANSWER: &[u8] = b"\x1b]7501;?";

/// What a program says it is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReportState {
    /// At rest, waiting for the person's next instruction.
    Idle,
    /// Working on its own.
    Working,
    /// Finished a piece of work.
    Done,
    /// Can't go on until the person does something.
    Blocked,
    /// Failed and stopped.
    Error,
    /// Not a state: remove the record with this id and every record
    /// beneath it (all of them, for an empty id).
    Clear,
}

/// What a blocked program needs from the person.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlockedKind {
    /// Approval to do something.
    Permission,
    /// An answer to type.
    Question,
    /// A login, password or other credential.
    Auth,
}

/// One status report, as the program sent it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// What it is doing.
    pub state: ReportState,
    /// What it needs, when blocked and it said.
    pub kind: Option<BlockedKind>,
    /// The record it is about: empty for the program's own, a path
    /// (`build/test`) for one of its sub-tasks.
    pub id: String,
    /// The program's stable name (`cargo`), empty if it didn't say.
    pub app: String,
    /// Its short label for people, decoded; empty if it didn't say.
    pub title: String,
    /// Its line for people, decoded; empty if it didn't say.
    pub msg: String,
    /// How far along it is, 0 to 100, if it said (only while working or
    /// blocked, as the library has it).
    pub progress: Option<u8>,
}

impl Screen {
    /// Take programs' status reports, and answer their query (see the
    /// module's docs), or stop. Off for a new screen.
    pub fn set_status_reports(&mut self, on: bool) -> Result<()> {
        // SAFETY: the sink is ours and alive; `&mut self` means no library
        // call (and so no callback) is running.
        unsafe { (*self.sink.as_ptr()).status = on };
        configure(self, self.raw.as_ref().context(UNUSABLE)?)
    }
}

/// Register (or take away) the report callback on a terminal, as the
/// screen's sink says: on a new terminal, and on one rebuilt after a failure.
pub(crate) fn configure(screen: &Screen, raw: &Raw) -> Result<()> {
    // SAFETY: the sink is ours and alive; no callback runs during `configure`.
    let on = unsafe { (*screen.sink.as_ptr()).status };
    let callback: ffi::ProgramStatusFn = on_program_status;
    let ptr = if on { callback as *const c_void } else { std::ptr::null() };
    raw.set_ptr(ffi::OPT_PROGRAM_STATUS, ptr, "registering status reports")
}

/// The report's text, copied (it lives only for the callback).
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

/// `GhosttyTerminalProgramStatusFn`: one valid report.
unsafe extern "C" fn on_program_status(
    _terminal: ffi::GhosttyTerminal,
    userdata: *mut c_void,
    report: *const ffi::GhosttyTerminalProgramStatus,
) {
    if report.is_null() {
        return;
    }
    // SAFETY: the library passes a report valid for the call.
    let report = unsafe { &*report };
    let state = match report.state {
        ffi::PROGRAM_STATUS_IDLE => ReportState::Idle,
        ffi::PROGRAM_STATUS_WORKING => ReportState::Working,
        ffi::PROGRAM_STATUS_DONE => ReportState::Done,
        ffi::PROGRAM_STATUS_BLOCKED => ReportState::Blocked,
        ffi::PROGRAM_STATUS_ERROR => ReportState::Error,
        ffi::PROGRAM_STATUS_CLEAR => ReportState::Clear,
        // A state a later library knows and this crate doesn't.
        _ => return,
    };
    let kind = match report.kind {
        ffi::PROGRAM_STATUS_KIND_PERMISSION => Some(BlockedKind::Permission),
        ffi::PROGRAM_STATUS_KIND_QUESTION => Some(BlockedKind::Question),
        ffi::PROGRAM_STATUS_KIND_AUTH => Some(BlockedKind::Auth),
        ffi::PROGRAM_STATUS_KIND_NONE => None,
        // A kind a later library knows and this crate doesn't.
        _ => None,
    };
    // SAFETY: the strings are the library's, valid for this call.
    let (id, app, title, msg) =
        unsafe { (text(&report.id), text(&report.app), text(&report.title), text(&report.message)) };
    let progress = u8::try_from(report.progress).ok().filter(|p| *p <= 100);
    // SAFETY: called by the library with the userdata we registered.
    unsafe { sink(userdata) }.push(Event::Status(Report { state, kind, id, app, title, msg, progress }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reports(screen: &mut Screen) -> Vec<Report> {
        screen
            .take_events()
            .into_iter()
            .filter_map(|e| match e {
                Event::Status(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    fn taking() -> Screen {
        let mut screen = Screen::new(80, 24).unwrap();
        screen.set_status_reports(true).unwrap();
        screen
    }

    #[test]
    fn a_screen_taking_reports_reads_them() {
        let mut screen = taking();
        screen.feed(b"\x1b]7501;state=working:app=cargo:progress=40\x1b\\");
        screen.feed(b"\x1b]7501;state=blocked:kind=permission:app=cargo\x07");
        screen.feed(b"\x1b]7501;state=done:id=build/test\x1b\\");
        screen.feed(b"\x1b]7501;state=clear\x1b\\");
        let got = reports(&mut screen);
        let report = |state, kind, id: &str, app: &str| Report {
            state,
            kind,
            id: id.into(),
            app: app.into(),
            title: String::new(),
            msg: String::new(),
            progress: None,
        };
        assert_eq!(
            got,
            [
                Report { progress: Some(40), ..report(ReportState::Working, None, "", "cargo") },
                report(ReportState::Blocked, Some(BlockedKind::Permission), "", "cargo"),
                report(ReportState::Done, None, "build/test", ""),
                report(ReportState::Clear, None, "", ""),
            ]
        );
    }

    #[test]
    fn a_reports_title_and_message_come_decoded_and_text_that_doesnt_decode_is_dropped() {
        let mut screen = taking();
        // "Fix the bug" and "Apply?", base64'd as the protocol has it.
        screen.feed(b"\x1b]7501;state=blocked:kind=permission:title=Rml4IHRoZSBidWc=:msg=QXBwbHk/\x1b\\");
        // Not base64: the report stands, without the text.
        screen.feed(b"\x1b]7501;state=working:title=%%%\x1b\\");
        let got = reports(&mut screen);
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!((got[0].title.as_str(), got[0].msg.as_str()), ("Fix the bug", "Apply?"));
        assert_eq!((got[1].state, got[1].title.as_str()), (ReportState::Working, ""));
        assert_eq!(got[0].progress, None);
    }

    #[test]
    fn a_screen_taking_reports_answers_the_query_and_nothing_else() {
        let mut screen = taking();
        // Device attributes, then the status query.
        screen.feed(b"\x1b[c\x1b]7501;?\x1b\\");
        let (answer, dropped) = screen.take_replies();
        assert_eq!(dropped, 0);
        assert!(answer.starts_with(QUERY_ANSWER), "{:?}", String::from_utf8_lossy(&answer));
        assert!(answer.ends_with(b"\x1b\\"), "{:?}", String::from_utf8_lossy(&answer));
        assert!(!answer.windows(3).any(|w| w == b"\x1b[?"), "only the status query is answered");
        // Asked with BEL, answered with BEL.
        screen.feed(b"\x1b]7501;?\x07");
        let (answer, _) = screen.take_replies();
        assert!(answer.starts_with(QUERY_ANSWER) && answer.ends_with(b"\x07"));
    }

    #[test]
    fn a_new_screen_neither_reads_reports_nor_answers_the_query() {
        let mut screen = Screen::new(80, 24).unwrap();
        screen.feed(b"\x1b]7501;?\x1b\\\x1b]7501;state=working\x1b\\");
        assert!(reports(&mut screen).is_empty());
        assert!(screen.take_replies().0.is_empty());
        // Nor does one that stopped.
        let mut screen = taking();
        screen.set_status_reports(false).unwrap();
        screen.feed(b"\x1b]7501;?\x1b\\\x1b]7501;state=working\x1b\\");
        assert!(reports(&mut screen).is_empty());
        assert!(screen.take_replies().0.is_empty());
    }

    #[test]
    fn an_answering_screen_that_doesnt_take_reports_doesnt_answer_the_query() {
        // The app's: it answers what the driver's terminal answers, but
        // never this.
        let mut screen = Screen::new(80, 24).unwrap();
        screen.set_answers(Some(crate::Answers {
            scheme: crate::ColorScheme::Dark,
            cell_pixels: (8, 16),
            version: "yori test".into(),
        }));
        screen.feed(b"\x1b]7501;?\x1b\\");
        assert!(screen.take_replies().0.is_empty());
    }
}
