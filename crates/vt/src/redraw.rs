//! The redraw: escape sequences that recreate a screen on a receiving
//! terminal, whatever that terminal showed before (decision D16,
//! docs/sessions.md "Screens").
//!
//! libghostty-vt's VT formatter writes a screen's cells, styles, modes,
//! scroll region, tab stops, cursor and pen, but on its own it assumes a
//! fresh receiver and leaves gaps. The redraw is built from these parts,
//! in order:
//!
//! 1. **Reset** the receiver ([`RESET`]): what a soft reset does except
//!    the person's look (palette, default colours, cursor shape, alternate
//!    scroll), every mode the formatter may set back to its default,
//!    hyperlink and screen cleared. The receiver stays on the screen
//!    (primary or alternate) it is on, and its scrollback is left alone.
//! 2. **Program-set state the formatter doesn't carry:** the title
//!    (OSC 2), the working directory (OSC 7, written here because the
//!    formatter's copy carries a stray NUL), the default foreground,
//!    background and cursor colours the program set (OSC 10/11/12), only
//!    the palette entries it changed (OSC 4), and the cursor shape
//!    (DECSCUSR, from the render state).
//! 3. **The primary screen, if a program is on the alternate screen:** a
//!    snapshot copy of the terminal leaves the alternate screen the way the
//!    program entered it, and that copy's primary screen is formatted, so
//!    the program's eventual exit shows the right screen. Then the
//!    alternate screen is entered and what the primary screen's formatting
//!    left set ([`BETWEEN_SCREENS`]: scroll region, left and right
//!    margins, origin mode, autowrap, insert mode, pen, protection) is put back, so the
//!    active screen lands as on a fresh receiver.
//! 4. **The active screen**, formatted with soft wraps kept (`unwrap`), so
//!    a later resize reflows the same lines, and with a pending wrap kept
//!    wherever the cursor is (the formatter keeps one only at the right
//!    edge; see [`keep_pending_wrap`]). Only the visible rows are
//!    written, not the scrollback. The size follows the screen's size and
//!    how varied its styles are: tens of bytes per cell when every cell is
//!    styled differently, so a big, dense screen can pass the protocol's
//!    16 MiB frame limit (`Screen::redraw_within` checks for a limit).
//! 5. **The unfinished sequence**, if output stopped in the middle of one,
//!    so the live output that follows completes it on the receiver too. If
//!    it was too long to keep, [`SWALLOW`] instead.

use crate::ffi::{self, GhosttyColorRgb, mode};
use crate::raw::{Format, Raw, Rows, extra};
use anyhow::{Context as _, Result};
use std::ffi::c_int;
use std::fmt::Write as _;
use std::ops::Range;
use std::sync::OnceLock;

/// The longest unfinished sequence kept for a redraw. A longer one (a huge
/// clipboard write cut mid-way, say) is replaced by [`SWALLOW`].
pub(crate) const MAX_CONTINUATION: usize = 64 * 1024;

/// An OSC string that does nothing, written in place of an unfinished
/// sequence that was too long to keep. The rest of it, arriving live, fills
/// this string and its terminator (BEL or ST) ends it, so the receiver
/// swallows it instead of printing it. It starts with `-`, so whatever
/// arrives can never make it an OSC with a number: an OSC whose content
/// doesn't start with a number and `;` does nothing, and the rest of a
/// clipboard write can't read as a clipboard query on a late joiner. Only
/// string sequences (OSC, DCS, APC) grow past [`MAX_CONTINUATION`]: an
/// unfinished CSI or character is always a few bytes, and is kept.
pub(crate) const SWALLOW: &[u8] = b"\x1b]-";

/// Puts a receiving terminal into the state the formatter assumes, without
/// touching what is the person's own look on a real terminal: its palette,
/// default colours (OSC 10/11/12), cursor shape and blinking (DECSCUSR, mode
/// 12) and alternate scroll (mode 1007). A program that changed those gets them
/// in the redraw's next part; a fresh receiver (the app's panes) already has
/// the defaults.
///
/// So no DECSTR, which would reset the palette and cursor shape too: its
/// other parts one by one instead. Every mode back to its default except:
/// the alternate-screen modes (47, 1047, 1049) and save cursor (1048), so a
/// client that draws on its own alternate screen keeps it; modes that are a
/// person's keyboard preferences on a real terminal (8 autorepeat, 67
/// backarrow, 1035, 1036 and 1039 Alt/NumLock), which don't affect the
/// screen; and the look above (12, 1007). 40 is reset before 3 so the
/// 80/132 column switch never fires. The left and right margins go back to
/// the full width while mode 69 allows setting them, then the top and
/// bottom ones. Then the Kitty keyboard flags, modifyOtherKeys, the main
/// status display, the checksum extension, the character sets, any open
/// hyperlink, the pen and protection (DECSCA 1 then 0, so the last
/// protection mode is DEC's and the clear below erases every cell). A space
/// printed at home uses up any pending single shift; the cursor saved there
/// (DECSC) is what DECSTR's reset of the saved cursor leaves; and then the
/// screen is cleared.
pub(crate) const RESET: &str = concat!(
    "\x1b[2;4;20l",
    "\x1b[12h",
    "\x1b[?69h\x1b[s",
    "\x1b[?1;40;3;4;5;6;9;45;66;69l",
    "\x1b[?1000;1002;1003;1004;1005;1006;1015;1016;1045l",
    "\x1b[?2004;2026;2027;2031;2033;2048;5522l",
    "\x1b[?7;25h",
    "\x1b[r",
    "\x1b[=0;1u",
    "\x1b[>4m",
    "\x1b[0$}",
    "\x1b[#y",
    "\x1b(B\x1b)B\x1b*B\x1b+B\x0f",
    "\x1b]8;;\x1b\\",
    "\x1b[0m\x1b[1\"q\x1b[0\"q",
    "\x1b[H \x1b[H\x1b7",
    "\x1b[2J",
);

/// Written after the primary screen behind an alternate one (part 3), so
/// the alternate screen's cells are drawn as on a fresh receiver: origin
/// mode off, the left and right margins back to the full width (set while
/// mode 69 allows it, then mode 69 off; otherwise its rows are drawn
/// inside the margins), then the scroll region back to the whole screen
/// (otherwise its line feeds scroll the region and push rows off it),
/// autowrap on (otherwise its soft-wrapped lines are cut), insert mode off,
/// the pen reset and protection off (1049 copies the primary screen's
/// cursor, protection and all, so its cells would be written protected).
/// The formatter sets each again after the cells if the program had.
const BETWEEN_SCREENS: &str = "\x1b[?6l\x1b[?69h\x1b[s\x1b[?69l\x1b[r\x1b[?7h\x1b[4l\x1b[0m\x1b[0\"q";

const WRAPAROUND: ffi::GhosttyMode = mode(7, false);
/// The alternate-screen modes, in the order a program would use them.
pub(crate) const ALT_SCREEN_MODES: [u16; 3] = [1049, 1047, 47];

/// The redraw of `term`. `with_primary` adds the primary screen behind an
/// alternate one (part 3). An error means the library failed to write a
/// screen out.
pub(crate) fn redraw(term: &Raw, with_primary: bool) -> Result<Vec<u8>> {
    let mut out = Vec::from(RESET);
    program_state(term, &mut out);

    let alt_mode = ALT_SCREEN_MODES.into_iter().find(|&m| term.mode(mode(m, false)));
    if term.active_screen() == Some(ffi::SCREEN_ALTERNATE) {
        // If the copy can't be made, the receiver shows a blank primary
        // screen once the program leaves the alternate one. The visible
        // screen below is still exact, which beats no redraw at all.
        let m = alt_mode.unwrap_or(1049);
        if let Some(primary) = with_primary.then(|| primary_copy(term, m)).flatten() {
            out.extend(screen(&primary)?);
        }
        // Enter the alternate screen here, right after the primary one,
        // so 1049 saves the cursor the primary screen just set (the
        // formatter then sets the same mode again, which does nothing).
        // The primary screen ended by setting what the program set, but
        // the formatter assumes a fresh receiver: put back what would
        // change where the alternate screen's cells land. 1049 clears the
        // alternate screen as it enters it; 47 and 1047 don't, so clear it.
        let _ = write!(Bytes(&mut out), "\x1b[?{m}h{BETWEEN_SCREENS}");
        if m != 1049 {
            out.extend(b"\x1b[2J");
        }
    }
    out.extend(screen(term)?);
    match term.continuation() {
        Some(rest) => out.extend(rest),
        None if term.get_bool(ffi::DATA_VT_GROUND) == Some(false) => out.extend(SWALLOW),
        None => {}
    }
    Ok(out)
}

/// The redraw when the library can't write the screen out: the reset, the
/// text without styles, the cursor.
pub(crate) fn plain(rows: &[String], (x, y): (u16, u16)) -> Vec<u8> {
    let mut out = Vec::from(RESET);
    out.extend(rows.join("\r\n").into_bytes());
    let _ = write!(Bytes(&mut out), "\x1b[{};{}H", u32::from(y) + 1, u32::from(x) + 1);
    out
}

/// Title, working directory, colours and cursor shape (part 2).
fn program_state(term: &Raw, out: &mut Vec<u8>) {
    let mut w = Bytes(out);
    // Both are written even when empty: that clears what the receiver had.
    let title = term.get_string(ffi::DATA_TITLE).unwrap_or_default();
    let _ = write!(w, "\x1b]2;{}\x1b\\", printable(&title));
    let pwd = term.get_string(ffi::DATA_PWD).unwrap_or_default();
    let _ = write!(w, "\x1b]7;{}\x1b\\", printable(crate::trim_nuls(&pwd)));

    let dynamic = [
        (10, ffi::DATA_COLOR_FOREGROUND, ffi::DATA_COLOR_FOREGROUND_DEFAULT),
        (11, ffi::DATA_COLOR_BACKGROUND, ffi::DATA_COLOR_BACKGROUND_DEFAULT),
        (12, ffi::DATA_COLOR_CURSOR, ffi::DATA_COLOR_CURSOR_DEFAULT),
    ];
    for (osc, current, default) in dynamic {
        if let Some(rgb) = term.get_rgb(current).filter(|&rgb| Some(rgb) != term.get_rgb(default)) {
            let _ = write!(w, "\x1b]{osc};{}\x1b\\", spec(rgb));
        }
    }
    if let (Some(current), Some(default)) =
        (term.palette(ffi::DATA_COLOR_PALETTE), term.palette(ffi::DATA_COLOR_PALETTE_DEFAULT))
    {
        for (i, (now, was)) in current.iter().zip(default.iter()).enumerate() {
            if now != was {
                let _ = write!(w, "\x1b]4;{i};{}\x1b\\", spec(*now));
            }
        }
    }

    if let Some(shape) = term.cursor_shape().filter(|&shape| Some(shape) != default_cursor_shape()) {
        let _ = write!(w, "\x1b[{} q", decscusr(shape));
    }
}

/// A copy of `term` showing its primary screen, as it will when the
/// program leaves the alternate screen with `alt_mode`.
pub(crate) fn primary_copy(term: &Raw, alt_mode: u16) -> Option<Raw> {
    let mut copy = term.snapshot_copy().ok()?;
    // The copy's parser may be mid-sequence, like the original's: the ESC
    // below ends whatever was unfinished first (and anything that prints
    // lands on the alternate screen, which is thrown away).
    copy.write(format!("\x1b[?{alt_mode}l").as_bytes());
    Some(copy)
}

/// The active screen of `term` (parts 3 and 4).
///
/// The formatter writes modes before the cells, so with autowrap off a
/// soft-wrapped line would be cut at the right edge. Autowrap is turned on
/// while formatting (the mode bit only, nothing else changes) and turned
/// off again after the cells. If it can't be turned on, soft wraps are
/// written as line breaks instead (`unwrap` off): text and cursor are still
/// exact. If it can't be turned off again, the program's own screen would
/// stay changed, so that is an error rather than something to ignore.
///
/// With soft wraps kept, the formatter writes erased cells at the start of
/// a wrapped line's next row as a cursor move, which can't wrap: they and
/// the rest of that row would land on the row before. So the cells are
/// checked by writing them to a fresh terminal; if its text differs, soft
/// wraps are written as line breaks instead.
///
/// A pending wrap away from the right edge is then put back
/// ([`keep_pending_wrap`]).
fn screen(term: &Raw) -> Result<Vec<u8>> {
    let no_wrap = !term.mode(WRAPAROUND);
    let unwrap = !no_wrap || term.set_mode(WRAPAROUND, true).is_ok();
    let format = |unwrap| Format { emit: ffi::FORMAT_VT, unwrap, trim: false, extra: extra(true) };
    let mut out = term.format(format(unwrap), Rows::Active);
    if unwrap && out.as_ref().is_ok_and(|cells| !lands_the_same(term, cells)) {
        out = term.format(format(false), Rows::Active);
    }
    if no_wrap && unwrap {
        term.set_mode(WRAPAROUND, false).context("turning autowrap back off")?;
    }
    let mut out = out?;
    if let Some(kept) = keep_pending_wrap(term, &out) {
        out = kept;
    }
    if no_wrap {
        out.extend(b"\x1b[?7l");
    }
    Ok(out)
}

/// `cells` (the formatter's output for `term`'s active screen) with the
/// cursor's pending wrap kept when it isn't at the right edge, or `None`
/// when there's nothing to keep (or it can't be kept).
///
/// libghostty-vt keeps a pending wrap when a back tab (CBT) moves the
/// cursor away from the right edge, and sets one at a right margin
/// (DECSLRM) too, so the next character printed goes to the start of the
/// next line (scrolling at the bottom) and a combining mark joins the cell
/// under the cursor. The formatter restores a pending wrap only at the
/// right edge: anywhere else it places the cursor with a CUP, which clears
/// it, so the receiver would print the next character in place.
///
/// A pending wrap can only be made by printing, so it is made before the
/// cells: after the formatter's modes, so the saved cursor below has the
/// program's origin mode and an alternate-screen mode 1049 (which saves
/// the cursor again even on the alternate screen) has already run, and
/// before its tab stops, scroll region and margins, so the whole screen is
/// still the region, as the reset (or [`BETWEEN_SCREENS`]) left it. There:
/// a tab stop at the cursor's column alone, a space printed at the right
/// edge of its row (a pending wrap there), a back tab to that column
/// (which keeps it, as it did on the original), DECSC to save it all, and
/// the space erased. The formatter's tab stops and cells follow; its CUP
/// becomes DECRC, which puts the cursor back with its pending wrap. DECRC
/// also puts back the pen, protection and character sets as they were
/// before the cells, which the formatter sets after the cursor.
///
/// This leaves the receiver's saved cursor at the redraw's cursor, waiting
/// to wrap, instead of the reset's (home, with defaults: what a program
/// that never saved one restores). So a restore without a save (DECRC,
/// `CSI u`, leaving mode 1049 while on the primary screen) lands there on
/// the receiver and at home on the original, and the next character
/// scrolls the receiver. The formatter's own pending wrap at the right edge
/// over a blank cell does the same. The cursor a program saved isn't
/// carried either way (docs/sessions.md, "What a redraw carries").
///
/// The result is checked on a fresh terminal: if its text, cursor or
/// pending wrap differs (a newer library that clears the wrap on a back
/// tab, say), the formatter's own output stands.
fn keep_pending_wrap(term: &Raw, cells: &[u8]) -> Option<Vec<u8>> {
    let (cols, _) = term.size();
    let (x, y) = (term.get_u16(ffi::DATA_CURSOR_X)?, term.get_u16(ffi::DATA_CURSOR_Y)?);
    if term.get_bool(ffi::DATA_CURSOR_PENDING_WRAP) != Some(true) || x.saturating_add(1) >= cols {
        return None;
    }
    // The formatter writes its tab stops, starting with TBC (CSI 3 g),
    // straight after the modes, which are all CSI … h or l.
    let tabs = cells.windows(4).position(|w| w == b"\x1b[3g")?;
    let cup = last_cursor_position(cells).filter(|cup| cup.start > tabs)?;
    let (row, col) = (u32::from(y) + 1, u32::from(x) + 1);
    let mut out = cells[..tabs].to_vec();
    let _ =
        write!(Bytes(&mut out), "\x1b[3g\x1b[{row};{col}H\x1bH\x1b[{row};{cols}H \x1b[Z\x1b7\x1b[{row};{cols}H\x1b[X");
    out.extend(&cells[tabs..cup.start]);
    out.extend(b"\x1b8");
    out.extend(&cells[cup.end..]);
    lands_with_the_cursor(term, &out).then_some(out)
}

/// Where in `cells` the formatter's last CUP (`ESC [ row ; col H`) is: the
/// cursor's position, written after the cells. What follows it (the pen,
/// hyperlink, protection, keyboard flags and character sets) holds no CUP:
/// an OSC 8 can't hold an ESC.
fn last_cursor_position(cells: &[u8]) -> Option<Range<usize>> {
    (0..cells.len()).rev().find_map(|i| {
        let rest = cells[i..].strip_prefix(b"\x1b[")?;
        let row = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let rest = rest[row..].strip_prefix(b";")?;
        let col = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        (row > 0 && col > 0 && rest.get(col) == Some(&b'H')).then(|| i..i + 2 + row + 1 + col + 1)
    })
}

/// Whether `out`, written to a fresh terminal of `term`'s size on the same
/// screen (as the receiver is by then: [`redraw`] enters the alternate
/// screen before its cells), shows the same text and leaves the cursor
/// where `term`'s is, pending wrap and all. If no fresh terminal can be
/// made, there's nothing to check against.
fn lands_with_the_cursor(term: &Raw, out: &[u8]) -> bool {
    let (cols, rows) = term.size();
    let Ok(mut fresh) = Raw::new(cols, rows) else { return true };
    if term.active_screen() == Some(ffi::SCREEN_ALTERNATE) {
        fresh.write(b"\x1b[?1049h");
    }
    fresh.write(out);
    let cursor = |t: &Raw| {
        (t.get_u16(ffi::DATA_CURSOR_X), t.get_u16(ffi::DATA_CURSOR_Y), t.get_bool(ffi::DATA_CURSOR_PENDING_WRAP))
    };
    cursor(&fresh) == cursor(term) && fresh.active_text().ok() == term.active_text().ok()
}

/// Whether the formatted `cells` of `term`'s active screen, written to a
/// fresh terminal of its size, show the same text. If no fresh terminal
/// can be made, there's nothing to check against: they are taken as is.
fn lands_the_same(term: &Raw, cells: &[u8]) -> bool {
    let (cols, rows) = term.size();
    let Ok(mut fresh) = Raw::new(cols, rows) else { return true };
    fresh.write(cells);
    fresh.active_text().ok() == term.active_text().ok()
}

/// The cursor shape of a terminal nobody has changed.
pub(crate) fn default_cursor_shape() -> Option<(c_int, bool)> {
    static DEFAULT: OnceLock<Option<(c_int, bool)>> = OnceLock::new();
    *DEFAULT.get_or_init(|| Raw::new(1, 1).ok()?.cursor_shape())
}

/// The DECSCUSR number for a shape: 1/2 block, 3/4 underline, 5/6 bar
/// (odd numbers blink).
fn decscusr((style, blinking): (c_int, bool)) -> u8 {
    let steady = match style {
        ffi::CURSOR_UNDERLINE => 4,
        ffi::CURSOR_BAR => 6,
        ffi::CURSOR_BLOCK | ffi::CURSOR_BLOCK_HOLLOW => 2,
        _ => 2,
    };
    if blinking { steady - 1 } else { steady }
}

fn spec(rgb: GhosttyColorRgb) -> String {
    format!("rgb:{:02x}/{:02x}/{:02x}", rgb.r, rgb.g, rgb.b)
}

/// Text safe inside an OSC string: no control characters.
fn printable(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).chars().filter(|c| !c.is_control()).collect()
}

/// `fmt::Write` into a byte buffer. It never fails, which is why the
/// `let _ = write!(...)` results in this file are safe to drop.
struct Bytes<'a>(&'a mut Vec<u8>);

impl std::fmt::Write for Bytes<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}
