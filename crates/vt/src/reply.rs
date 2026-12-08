//! Answers to programs' queries, for the app: while a pane
//! drives, the app's own libghostty-vt answers what a program asks its
//! terminal (device attributes, mode and status reports, colour queries,
//! the cell size in pixels, the colour scheme, the terminal's version),
//! and the app sends the answers as the pane's input, as a person's own
//! terminal does under `yori attach`.
//!
//! Off for a new screen ([`Screen::set_answers`] turns it on), so the
//! daemon's screens answer nothing (the driver's terminal does) but the
//! status query, while they take status reports (`status.rs`).
//!
//! Only what Yori really does is answered. What libghostty-vt would say
//! for features the app doesn't have is never sent: the capability list
//! it answers XTGETTCAP from (its own terminal's), its APC protocols
//! (Kitty graphics, the glyph protocol, which is also turned off) and
//! drag and drop (OSC 72). The window title report and the screen
//! checksum (DECRQCRA) stay off, as libghostty-vt leaves them.
//! The answers wait in the screen until [`Screen::take_replies`], at most
//! [`MAX_PENDING_REPLIES`] bytes of them (a program asking in a loop gets
//! the first answers and no more until they're taken).

use crate::raw::Raw;
use crate::{Screen, ffi, sink};
use anyhow::Result;
use std::ffi::c_void;

/// The most answer bytes a screen keeps waiting to be taken.
pub const MAX_PENDING_REPLIES: usize = 64 << 10;

/// Whether the app's look is dark or light, for programs that ask (`CSI ?
/// 996 n`) or asked to be told when it changes (mode 2031).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorScheme {
    /// Light text on a dark background.
    Dark,
    /// Dark text on a light background.
    Light,
}

impl ColorScheme {
    fn raw(self) -> std::ffi::c_int {
        match self {
            ColorScheme::Dark => ffi::COLOR_SCHEME_DARK,
            ColorScheme::Light => ffi::COLOR_SCHEME_LIGHT,
        }
    }
}

/// What a screen answers with, once answering: see [`Screen::set_answers`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answers {
    /// The colour scheme (`CSI ? 996 n`, and mode 2031's reports).
    pub scheme: ColorScheme,
    /// A cell's size in device pixels, `(width, height)`: `CSI 14 t` and
    /// `CSI 16 t`, and mode 2048's in-band size reports.
    pub cell_pixels: (u32, u32),
    /// The terminal's name and version, as `CSI > q` (XTVERSION) answers.
    pub version: String,
}

#[derive(Default)]
pub(crate) struct Replies {
    pub(crate) answers: Option<Answers>,
    bytes: Vec<u8>,
    /// Answers dropped since the last take, the pending ones being full.
    dropped: usize,
}

pub(crate) fn configure(raw: &Raw) -> Result<()> {
    // Registered on every screen; each answers only while `answers` is set.
    let write: ffi::WritePtyFn = on_write_pty;
    let size: ffi::SizeFn = on_size;
    let scheme: ffi::ColorSchemeFn = on_color_scheme;
    let version: ffi::XtversionFn = on_xtversion;
    raw.set_ptr(ffi::OPT_WRITE_PTY, write as *const c_void, "registering answers")?;
    raw.set_ptr(ffi::OPT_SIZE, size as *const c_void, "registering size reports")?;
    raw.set_ptr(ffi::OPT_COLOR_SCHEME, scheme as *const c_void, "registering colour scheme reports")?;
    raw.set_ptr(ffi::OPT_XTVERSION, version as *const c_void, "registering the version report")?;
    // No glyph protocol: Yori draws no glyphs a program registers.
    let off = false;
    // SAFETY: live handle; GLYPH_PROTOCOL takes a `bool*`, alive for the call.
    crate::raw::check(
        unsafe { ffi::ghostty_terminal_set(raw.ptr(), ffi::OPT_GLYPH_PROTOCOL, std::ptr::from_ref(&off).cast()) },
        "turning the glyph protocol off",
    )
}

/// Whether `answer` is one libghostty-vt gives for a feature Yori
/// doesn't have, so it is never sent: XTGETTCAP's (`DCS 1 + r`, `DCS 0 +
/// r`), an APC protocol's (`ESC _`: Kitty graphics, glyphs) and drag and
/// drop's (`OSC 72`).
fn unsupported(answer: &[u8]) -> bool {
    answer.starts_with(b"\x1b_")
        || answer.starts_with(b"\x1b]72;")
        || (answer.len() >= 5 && answer.starts_with(b"\x1bP") && &answer[3..5] == b"+r")
}

impl Screen {
    fn replies(&self) -> &Replies {
        // SAFETY: the sink is ours and alive until drop; `&self` means no
        // library call (and so no callback writing to it) is running.
        unsafe { &(*self.sink.as_ptr()).replies }
    }

    fn replies_mut(&mut self) -> &mut Replies {
        // SAFETY: as above, and `&mut self` means nothing else reads it.
        unsafe { &mut (*self.sink.as_ptr()).replies }
    }

    /// Answer programs' queries with `answers` (`None`: answer nothing,
    /// as a new screen does). Answers wait for [`Screen::take_replies`].
    /// Turning answers off drops any still waiting.
    pub fn set_answers(&mut self, answers: Option<Answers>) {
        let replies = self.replies_mut();
        if answers.is_none() {
            replies.bytes.clear();
        }
        replies.answers = answers;
    }

    /// The answers the program's queries got since the last call, in
    /// order, as bytes for its input; and how many answers were dropped
    /// because [`MAX_PENDING_REPLIES`] were already waiting.
    pub fn take_replies(&mut self) -> (Vec<u8>, usize) {
        let replies = self.replies_mut();
        (std::mem::take(&mut replies.bytes), std::mem::take(&mut replies.dropped))
    }

    /// The report a program that turned on mode 2031 expects when the
    /// colour scheme changes (`CSI ? 997 ; 1 n` dark, `; 2 n` light),
    /// for the scheme it is answered with now. `None` when it didn't ask,
    /// or this screen answers nothing.
    pub fn color_scheme_report(&self) -> Option<Vec<u8>> {
        let scheme = self.replies().answers.as_ref()?.scheme;
        let raw = self.raw.as_ref()?;
        if !raw.mode(ffi::MODE_COLOR_SCHEME_REPORT) {
            return None;
        }
        let mut buf = [0u8; 32];
        let mut written = 0;
        // SAFETY: `buf` is writable for its length; `written` is a valid out pointer.
        let result = unsafe {
            ffi::ghostty_color_scheme_report_encode(scheme.raw(), buf.as_mut_ptr().cast(), buf.len(), &mut written)
        };
        (result == ffi::SUCCESS && written <= buf.len()).then(|| buf[..written].to_vec())
    }

    /// A cell's size in device pixels, for size reports, if answering.
    pub(crate) fn cell_pixels(&self) -> (u32, u32) {
        self.replies().answers.as_ref().map_or((0, 0), |a| a.cell_pixels)
    }
}

/// `GhosttyTerminalWritePtyFn`: an answer for the program.
unsafe extern "C" fn on_write_pty(_terminal: ffi::GhosttyTerminal, userdata: *mut c_void, data: *const u8, len: usize) {
    // SAFETY: called by the library with the userdata we registered (see `crate::sink`).
    let sink = unsafe { sink(userdata) };
    if data.is_null() || len == 0 {
        return;
    }
    // SAFETY: the library passes `len` bytes at `data`, valid for the call.
    let answer = unsafe { std::slice::from_raw_parts(data, len) };
    // A screen that answers nothing else still answers the status query
    // while it takes reports (`status.rs`).
    let status_query = sink.status && answer.starts_with(crate::status::QUERY_ANSWER);
    let replies = &mut sink.replies;
    if (replies.answers.is_none() && !status_query) || unsupported(answer) {
        return;
    }
    if replies.bytes.len() + len > MAX_PENDING_REPLIES {
        replies.dropped += 1;
        return;
    }
    replies.bytes.extend_from_slice(answer);
}

/// `GhosttyTerminalSizeFn`: the screen's size, with the cell in pixels.
unsafe extern "C" fn on_size(
    terminal: ffi::GhosttyTerminal,
    userdata: *mut c_void,
    out: *mut ffi::GhosttySizeReportSize,
) -> bool {
    // SAFETY: as in `on_write_pty`.
    let replies = &unsafe { sink(userdata) }.replies;
    let Some(answers) = replies.answers.as_ref() else { return false };
    // SAFETY: the library passes its live terminal; reading in a callback is allowed.
    let (cols, rows) =
        unsafe { (crate::raw::get_u16(terminal, ffi::DATA_COLS), crate::raw::get_u16(terminal, ffi::DATA_ROWS)) };
    let (Some(columns), Some(rows), false) = (cols, rows, out.is_null()) else { return false };
    let (cell_width, cell_height) = answers.cell_pixels;
    // SAFETY: `out` is the library's, valid for writing during the call.
    unsafe { out.write(ffi::GhosttySizeReportSize { rows, columns, cell_width, cell_height }) };
    true
}

/// `GhosttyTerminalColorSchemeFn`: dark or light.
unsafe extern "C" fn on_color_scheme(
    _terminal: ffi::GhosttyTerminal,
    userdata: *mut c_void,
    out: *mut std::ffi::c_int,
) -> bool {
    // SAFETY: as in `on_write_pty`.
    let replies = &unsafe { sink(userdata) }.replies;
    let (Some(answers), false) = (replies.answers.as_ref(), out.is_null()) else { return false };
    // SAFETY: `out` is the library's, valid for writing during the call.
    unsafe { out.write(answers.scheme.raw()) };
    true
}

/// `GhosttyTerminalXtversionFn`: our name and version. Borrowed from the
/// sink, which outlives the call.
unsafe extern "C" fn on_xtversion(_terminal: ffi::GhosttyTerminal, userdata: *mut c_void) -> ffi::GhosttyString {
    // SAFETY: as in `on_write_pty`.
    let replies = &unsafe { sink(userdata) }.replies;
    match replies.answers.as_ref() {
        Some(a) if !a.version.is_empty() => ffi::GhosttyString { ptr: a.version.as_ptr(), len: a.version.len() },
        // Answering nothing: `on_write_pty` drops whatever is answered.
        _ => ffi::GhosttyString { ptr: std::ptr::null(), len: 0 },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DefaultColors, RenderState, Rgb};

    fn answering(scheme: ColorScheme) -> Screen {
        let mut s = Screen::new(40, 6).unwrap();
        s.set_default_colors(&DefaultColors {
            foreground: Some(Rgb::new(0xC9, 0xCE, 0xD6)),
            background: Some(Rgb::new(0x11, 0x14, 0x19)),
            ..DefaultColors::default()
        })
        .unwrap();
        s.set_answers(Some(Answers { scheme, cell_pixels: (9, 20), version: "yori 1.2.3".into() }));
        s
    }

    fn answer(s: &mut Screen, query: &[u8]) -> String {
        s.feed(query);
        String::from_utf8_lossy(&s.take_replies().0).into_owned()
    }

    #[test]
    fn a_new_screen_answers_nothing() {
        let mut s = Screen::new(40, 6).unwrap();
        s.feed(b"\x1b[6n\x1b]11;?\x1b\\\x1b[c\x1b[?996n\x1b[16t\x1b[>q");
        assert_eq!(s.take_replies(), (Vec::new(), 0));
        s.feed(b"\x1b[?2031h");
        assert_eq!(s.color_scheme_report(), None);
    }

    #[test]
    fn queries_are_answered_with_the_screens_own_colours_size_and_scheme() {
        let mut s = answering(ColorScheme::Dark);
        assert_eq!(answer(&mut s, b"\x1b[3;5H\x1b[6n"), "\x1b[3;5R");
        assert_eq!(answer(&mut s, b"\x1b]11;?\x1b\\"), "\x1b]11;rgb:1111/1414/1919\x1b\\");
        assert_eq!(answer(&mut s, b"\x1b]10;?\x07"), "\x1b]10;rgb:c9c9/cece/d6d6\x07");
        assert_eq!(answer(&mut s, b"\x1b[?996n"), "\x1b[?997;1n");
        assert_eq!(answer(&mut s, b"\x1b[16t"), "\x1b[6;20;9t");
        assert_eq!(answer(&mut s, b"\x1b[18t"), "\x1b[8;6;40t");
        assert!(answer(&mut s, b"\x1b[>q").contains("yori 1.2.3"));
        assert!(answer(&mut s, b"\x1b[c").starts_with("\x1b[?"));
        assert_eq!(answer(&mut s, b"\x1b[?2004$p"), "\x1b[?2004;2$y");
        // A colour the program set is what it's told.
        assert_eq!(answer(&mut s, b"\x1b]11;rgb:20/30/40\x1b\\\x1b]11;?\x1b\\"), "\x1b]11;rgb:2020/3030/4040\x1b\\");
        // Off again: nothing, and nothing kept from before.
        s.feed(b"\x1b[6n");
        s.set_answers(None);
        assert_eq!(answer(&mut s, b"\x1b[6n"), "");
    }

    #[test]
    fn what_yori_doesnt_support_is_never_answered() {
        let mut s = answering(ColorScheme::Dark);
        for query in [
            &b"\x1bP+q544e\x1b\\"[..],                     // XTGETTCAP TN
            b"\x1bP+q524742\x1b\\",                        // XTGETTCAP RGB
            b"\x1bP+q536d756c78\x1b\\",                    // XTGETTCAP Smulx
            b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\", // Kitty graphics
            b"\x1b]72;t=q:i=3\x1b\\",                      // drag and drop
            b"\x1b]2;title\x1b\\\x1b[21t",                 // the title report
            b"\x1b[1;1;1;1;1;1*y",                         // DECRQCRA
        ] {
            assert_eq!(answer(&mut s, query), "", "{}", String::from_utf8_lossy(query).escape_debug());
        }
        // What it does support still is.
        assert_eq!(answer(&mut s, b"\x1b[6n"), "\x1b[1;1R");
        assert!(answer(&mut s, b"\x1bP$q q\x1b\\").starts_with("\x1bP1$r"), "DECRQSS");
    }

    #[test]
    fn the_scheme_report_goes_only_to_a_program_that_asked() {
        let mut s = answering(ColorScheme::Dark);
        assert_eq!(s.color_scheme_report(), None);
        s.feed(b"\x1b[?2031h");
        assert_eq!(s.color_scheme_report().as_deref(), Some(&b"\x1b[?997;1n"[..]));
        s.set_answers(Some(Answers { scheme: ColorScheme::Light, cell_pixels: (9, 20), version: String::new() }));
        assert_eq!(s.color_scheme_report().as_deref(), Some(&b"\x1b[?997;2n"[..]));
        assert_eq!(answer(&mut s, b"\x1b[?996n"), "\x1b[?997;2n");
        s.feed(b"\x1b[?2031l");
        assert_eq!(s.color_scheme_report(), None);
    }

    #[test]
    fn in_band_size_reports_say_the_cell_in_pixels() {
        let mut s = answering(ColorScheme::Dark);
        assert_eq!(answer(&mut s, b"\x1b[?2048h"), "\x1b[48;6;40;120;360t");
        s.resize(50, 8).unwrap();
        assert_eq!(String::from_utf8_lossy(&s.take_replies().0), "\x1b[48;8;50;160;450t");
    }

    #[test]
    fn answers_waiting_are_bounded() {
        let mut s = answering(ColorScheme::Dark);
        let flood = b"\x1b[6n".repeat(50_000);
        s.feed(&flood);
        let (bytes, dropped) = s.take_replies();
        assert!(bytes.len() <= MAX_PENDING_REPLIES, "{}", bytes.len());
        assert!(bytes.len() > MAX_PENDING_REPLIES - 16);
        assert!(dropped > 0);
        assert_eq!(s.take_replies(), (Vec::new(), 0), "taken");
    }

    #[test]
    fn new_defaults_leave_the_colours_a_program_set() {
        // A theme switch: the defaults change, what the
        // program set itself (OSC 4, 11) stays.
        let mut s = answering(ColorScheme::Dark);
        let mut palette = [Rgb::default(); 256];
        palette[1] = Rgb::new(1, 1, 1);
        palette[2] = Rgb::new(2, 2, 2);
        s.set_default_colors(&DefaultColors {
            foreground: Some(Rgb::new(0xC9, 0xCE, 0xD6)),
            background: Some(Rgb::new(0x11, 0x14, 0x19)),
            cursor: None,
            palette: Some(palette),
        })
        .unwrap();
        s.feed(b"\x1b]4;1;rgb:12/34/56\x1b\\\x1b]11;rgb:20/30/40\x1b\\");
        palette[1] = Rgb::new(9, 9, 9);
        palette[2] = Rgb::new(0x2E, 0x8F, 0x5E);
        s.set_default_colors(&DefaultColors {
            foreground: Some(Rgb::new(0x2F, 0x36, 0x40)),
            background: Some(Rgb::new(0xFB, 0xFB, 0xFC)),
            cursor: None,
            palette: Some(palette),
        })
        .unwrap();
        let mut state = RenderState::new().unwrap();
        state.update(&mut s).unwrap();
        let colors = state.colors();
        assert_eq!(colors.background, Rgb::new(0x20, 0x30, 0x40), "the program's own background");
        assert_eq!(colors.foreground, Rgb::new(0x2F, 0x36, 0x40), "the new default text");
        assert_eq!(colors.palette[1], Rgb::new(0x12, 0x34, 0x56), "the program's own colour 1");
        assert_eq!(colors.palette[2], Rgb::new(0x2E, 0x8F, 0x5E), "the new theme's colour 2");
        // A reset by the program (OSC 111) goes back to the new default.
        s.feed(b"\x1b]111\x1b\\");
        state.update(&mut s).unwrap();
        assert_eq!(state.colors().background, Rgb::new(0xFB, 0xFB, 0xFC));
    }
}
