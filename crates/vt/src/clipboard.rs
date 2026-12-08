//! Clipboard reads by programs are never allowed.
//! [`Reads`] takes them out of a terminal's output, for the daemon (every
//! client) and for `yori attach` (a second line):
//! one filter for both.
//!
//! **What a read is** is whatever libghostty-vt's parser would act on as
//! one: an OSC 52 whose data is `?`
//! (`ESC ] 52 ; <selection> ; ?`, ended by BEL or by the ESC of ST or of
//! the next sequence, with any selection, even none), or an OSC 5522 (the
//! kitty clipboard protocol) whose metadata says `type=read`. Read as that
//! parser reads it:
//!
//! - the OSC opens with `ESC ]`, or with a bare 0x9D anywhere outside
//!   ground, a string or a DCS payload (inside a CSI, say); in ground a
//!   high byte is UTF-8, never a control;
//! - inside it the C0 bytes other than BEL, CAN, SUB and ESC do nothing,
//!   so they are skipped (a `\x01` in the middle doesn't hide a query); and
//!   after an ESC, C0 bytes run and the ESC still waits for its next byte;
//! - BEL or ESC ends it, and CAN or SUB cancels it (then it does nothing).
//!
//! The filter follows the parser's state over the whole stream (`Vt`),
//! so it knows when a byte opens an OSC. From the byte that opens one it
//! holds the OSC back, at most [`MAX_HELD`] bytes, until it can tell: not
//! a read (then everything held goes on, and the rest streams), or a read
//! (then the whole OSC is dropped, to its end). A dropped OSC opened by
//! `ESC ]` and ended by BEL is replaced by ST (`ESC \`), which does
//! nothing, so whatever came before it ends as on the daemon's own screen;
//! one ended by an ESC keeps that ESC, the start of what follows. One
//! opened by 0x9D keeps that 0x9D, as an empty OSC, before the byte that
//! ends it: 0x9D is what cut short the sequence or string it came in (an
//! APC, say, which then isn't run), and members' terminals must cut it
//! short the same way, not end it. For safety it also drops what only
//! another terminal might take as a read: a selection of up to 16 bytes
//! (xterm's form), a query followed by 0x9C (8-bit ST), and an OSC 5522
//! whose metadata is too long to read. Writes and every other byte pass
//! unchanged and in order.
//!
//! A redraw ends with the unfinished sequence its screen stopped in (the
//! live output after it completes it, docs/sessions.md, Screens), so one
//! taken while an OSC is held or dropped would hand a joiner what members
//! weren't sent: [`Reads::redraw`] puts a bare ESC in its place, the state
//! members' terminals are in for what comes next. A screen restored in the
//! middle of one primes its filter with its unfinished sequence
//! ([`Reads::after`]).

mod vt;

use crate::redraw::SWALLOW;
use vt::{Vt, next, quiet_c0};

/// What goes in place of a dropped OSC ended by BEL: ST, which ends any
/// string before it and does nothing else.
pub const IN_PLACE: &[u8] = b"\x1b\\";

/// The longest selection held as a possible query. libghostty-vt takes one
/// byte (or none); xterm takes several.
const MAX_SELECTION: usize = 16;

/// The longest OSC 5522 metadata held to see whether it reads: kitty's
/// own fields (an encoded mime type, a name, an id of up to 512 bytes) fit
/// with room to spare.
const MAX_METADATA: usize = 4096;

/// The most ever held back: the byte that opened the OSC, `5522;` and its
/// metadata (an OSC 52's start is shorter).
pub const MAX_HELD: usize = 1 + 5 + MAX_METADATA;

const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
const ESC: u8 = 0x1b;

/// How far into an OSC the filter has got.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Osc {
    /// Nothing yet.
    #[default]
    Start,
    Five,
    FiftyTwo,
    /// `52 ;` and so many selection bytes.
    Selection(usize),
    /// `52 ; <selection> ;`.
    Data,
    /// `52 ; <selection> ; ?`: a read once it ends.
    Query,
    FiftyFive,
    FiveFiveTwo,
    FiveFiveTwoTwo,
    /// `5522 ;` and its metadata so far.
    Metadata,
    /// Not a read: it streams.
    Pass,
    /// A read: dropped to its end.
    Drop,
}

/// Takes clipboard reads out of one terminal's output.
#[derive(Debug, Default)]
pub struct Reads {
    vt: Vt,
    osc: Osc,
    /// The OSC held back, from the byte that opened it: at most [`MAX_HELD`].
    held: Vec<u8>,
    /// The byte that opened the OSC now: `]` (after an ESC) or 0x9D.
    opener: u8,
}

impl Reads {
    /// A filter that has seen `bytes` already (what they let through
    /// isn't sent again): for a screen restored with `bytes` as its
    /// unfinished sequence.
    pub fn after(bytes: &[u8]) -> Reads {
        let mut reads = Reads::default();
        reads.filter(bytes);
        reads
    }

    /// `bytes` without clipboard reads, holding back the start of an OSC
    /// that may be one until the next bytes say.
    pub fn filter(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(bytes.len() + self.held.len());
        for &b in bytes {
            self.byte(b, &mut out);
        }
        out
    }

    /// The OSC held back now (tests).
    #[cfg(test)]
    fn held(&self) -> &[u8] {
        &self.held
    }

    /// Whether what follows is an OSC that members haven't been sent (held
    /// back or being dropped).
    fn withholding(&self) -> bool {
        self.vt == Vt::Osc && self.osc != Osc::Pass
    }

    /// `redraw`, of the screen that has seen everything this filter has,
    /// whose unfinished sequence is `continuation`. While an OSC is held
    /// back or dropped, the redraw's end (that OSC, as the screen keeps it,
    /// from the ESC that began it, with whatever that ESC ignored before
    /// its `]`; or the empty OSC that stands in for one too long to keep)
    /// becomes a bare ESC: where members' terminals are for what comes next.
    pub fn redraw(&self, mut redraw: Vec<u8>, continuation: Option<&[u8]>) -> Vec<u8> {
        if !self.withholding() {
            return redraw;
        }
        let tail = match continuation {
            Some(c) if !c.is_empty() && redraw.ends_with(c) => c.len(),
            _ if redraw.ends_with(SWALLOW) => SWALLOW.len(),
            _ => return redraw,
        };
        redraw.truncate(redraw.len() - tail);
        redraw.push(ESC);
        redraw
    }

    fn byte(&mut self, b: u8, out: &mut Vec<u8>) {
        if self.vt == Vt::Osc {
            return self.osc_byte(b, out);
        }
        let next = next(self.vt, b);
        if next == Vt::Osc {
            self.vt = Vt::Osc;
            self.osc = Osc::Start;
            self.opener = b;
            self.held.clear();
            self.held.push(b);
            return;
        }
        self.vt = next;
        out.push(b);
    }

    fn osc_byte(&mut self, b: u8, out: &mut Vec<u8>) {
        match b {
            BEL | ESC => self.end(b, out),
            CAN | SUB => {
                // Cancelled: it does nothing, read or not.
                if self.osc != Osc::Drop {
                    out.append(&mut self.held);
                } else if self.opener == 0x9d {
                    out.push(0x9d);
                }
                self.held.clear();
                out.push(b);
                self.vt = Vt::Ground;
            }
            // Ignored inside an OSC.
            b if quiet_c0(b) => {
                if self.osc == Osc::Pass {
                    out.push(b);
                }
            }
            b => self.content(b, out),
        }
    }

    /// A byte of the OSC's content.
    fn content(&mut self, b: u8, out: &mut Vec<u8>) {
        let next = match self.osc {
            Osc::Pass => {
                out.push(b);
                return;
            }
            Osc::Drop => return,
            Osc::Selection(_) | Osc::Data | Osc::Query => after_osc52(self.osc, b),
            Osc::Metadata => self.after_metadata(b),
            number @ (Osc::Start
            | Osc::Five
            | Osc::FiftyTwo
            | Osc::FiftyFive
            | Osc::FiveFiveTwo
            | Osc::FiveFiveTwoTwo) => after_number(number, b),
        };
        self.osc = next;
        match next {
            Osc::Pass => {
                out.append(&mut self.held);
                out.push(b);
            }
            Osc::Drop => self.held.clear(),
            _ => self.held.push(b),
        }
        debug_assert!(self.held.len() <= MAX_HELD);
    }

    /// Where a byte of an OSC 5522's metadata takes it: its end says
    /// whether it reads.
    fn after_metadata(&self, b: u8) -> Osc {
        match b {
            b';' => match is_kitty_read(&self.held[6..]) {
                true => Osc::Drop,
                false => Osc::Pass,
            },
            // Too long to tell: dropped, as a read could be.
            _ if self.held.len() >= MAX_HELD => Osc::Drop,
            _ => Osc::Metadata,
        }
    }

    /// The OSC ends with `b` (BEL or ESC).
    fn end(&mut self, b: u8, out: &mut Vec<u8>) {
        let read = match self.osc {
            Osc::Query | Osc::Drop => true,
            Osc::Metadata => is_kitty_read(&self.held[6..]),
            _ => false,
        };
        if read {
            self.held.clear();
            match (self.opener, b) {
                // An empty OSC in its place, cutting short what it came in.
                (0x9d, b) => out.extend_from_slice(&[0x9d, b]),
                (_, BEL) => out.extend_from_slice(IN_PLACE),
                (_, b) => out.push(b),
            }
        } else {
            out.append(&mut self.held);
            out.push(b);
        }
        self.osc = Osc::Start;
        self.vt = if b == BEL { Vt::Ground } else { Vt::Escape };
    }
}

/// Where a byte of the OSC's number takes an OSC whose number so far is
/// `osc`: on towards 52 or 5522, or, for any other OSC, [`Osc::Pass`].
fn after_number(osc: Osc, b: u8) -> Osc {
    match (osc, b) {
        (Osc::Start, b'5') => Osc::Five,
        (Osc::Five, b'2') => Osc::FiftyTwo,
        (Osc::Five, b'5') => Osc::FiftyFive,
        (Osc::FiftyTwo, b';') => Osc::Selection(0),
        (Osc::FiftyFive, b'2') => Osc::FiveFiveTwo,
        (Osc::FiveFiveTwo, b'2') => Osc::FiveFiveTwoTwo,
        (Osc::FiveFiveTwoTwo, b';') => Osc::Metadata,
        _ => Osc::Pass,
    }
}

/// Where a byte after `52 ;` takes an OSC 52 that is at `osc`: through its
/// selection to its data, which is a read if it is `?`.
fn after_osc52(osc: Osc, b: u8) -> Osc {
    match (osc, b) {
        (Osc::Selection(_), b';') => Osc::Data,
        (Osc::Selection(n), _) if n < MAX_SELECTION => Osc::Selection(n + 1),
        (Osc::Data, b'?') => Osc::Query,
        // `?` then 8-bit ST: a read to a terminal that takes 0x9C as ST.
        (Osc::Query, 0x9c) => Osc::Drop,
        _ => Osc::Pass,
    }
}

/// Whether an OSC 5522's `metadata` asks to read: any `type` field (of
/// `key=value` fields split by `:`, each part trimmed) whose value is
/// `read`. libghostty-vt takes only one of them; any is the safe side.
fn is_kitty_read(metadata: &[u8]) -> bool {
    let trim = |s: &[u8]| -> Vec<u8> {
        let space = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
        let start = s.iter().position(|b| !space(b)).unwrap_or(s.len());
        let end = s.iter().rposition(|b| !space(b)).map_or(start, |e| e + 1);
        s[start..end.max(start)].to_vec()
    };
    metadata.split(|&b| b == b':').any(|field| {
        field
            .iter()
            .position(|&b| b == b'=')
            .is_some_and(|eq| trim(&field[..eq]) == b"type" && trim(&field[eq + 1..]) == b"read")
    })
}

/// Whether an OSC numbered `n` with content `rest` (after `n ;`) is a
/// clipboard read, by the same rules as [`Reads`] (for a client that has
/// parsed the OSC already). The C0 bytes an OSC ignores are skipped.
pub fn is_read(n: u16, rest: &[u8]) -> bool {
    let rest: Vec<u8> = rest.iter().copied().filter(|&b| !quiet_c0(b)).collect();
    match n {
        52 => rest
            .iter()
            .position(|&b| b == b';')
            .is_some_and(|at| at <= MAX_SELECTION && matches!(&rest[at + 1..], b"?" | [b'?', 0x9c, ..])),
        5522 => {
            let metadata = rest.split(|&b| b == b';').next().unwrap_or_default();
            metadata.len() > MAX_METADATA || is_kitty_read(metadata)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
