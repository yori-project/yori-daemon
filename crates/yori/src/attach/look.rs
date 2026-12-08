//! The person's own look, and putting it back.
//!
//! A person's terminal has a look of its own: its palette, its default
//! foreground, background and cursor colours (OSC 10/11/12), its cursor
//! shape and blinking (DECSCUSR, mode 12) and alternate scroll (mode 1007).
//! Colour themes set by escape sequences live there. A
//! redraw never touches it, but a program can, and its changes reach the
//! person's terminal while they are attached. So `yori attach`:
//!
//! - asks the person's terminal for its look before it shows anything of
//!   the program ([`queries`]), and takes the answers out of their keys
//!   ([`Replies`]): a terminal answers in order, so the answers are the
//!   person's own look even if they arrive late, and the device attributes
//!   query last says when every answer is in. Their keys come through
//!   meanwhile exactly as typed, in order;
//! - notes which settings the program's output changes ([`Look::note`]);
//! - and when it detaches, or before it applies a fresh redraw, puts back
//!   only those ([`Look::undo`]): to the person's own value where their
//!   terminal answered, otherwise to the terminal's default (OSC 104 for
//!   that palette entry, 110–112, DECSCUSR 0, mode 1007 reset).

use super::scan::{Scan, Token, number_of};

const ST: &str = "\x1b\\";

/// Which settings of the look the program changed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Touched {
    palette: [bool; 256],
    /// OSC 10, 11, 12.
    colours: [bool; 3],
    /// DECSCUSR or mode 12.
    cursor: bool,
    /// Mode 1007.
    alt_scroll: bool,
}

impl Default for Touched {
    fn default() -> Self {
        Touched { palette: [false; 256], colours: [false; 3], cursor: false, alt_scroll: false }
    }
}

impl Touched {
    fn everything(&mut self) {
        self.palette = [true; 256];
        self.colours = [true; 3];
        self.cursor = true;
        self.alt_scroll = true;
    }

    fn note(&mut self, t: &Token) {
        if let Some((n, rest)) = t.osc() {
            self.note_osc(n, rest);
            return;
        }
        match t {
            Token::Csi { .. } => self.note_csi(t),
            // RIS: everything back to the terminal's defaults.
            Token::Esc { intermediates, last: b'c', .. } if intermediates.is_empty() => self.everything(),
            _ => {}
        }
    }

    /// What OSC `n`, its arguments `rest`, changes.
    fn note_osc(&mut self, n: u16, rest: &[u8]) {
        match n {
            4 => self.note_palette(rest),
            104 if rest.is_empty() => self.palette = [true; 256],
            104 => {
                for i in rest.split(|&b| b == b';').filter_map(number_of).filter(|&i| i < 256) {
                    self.palette[usize::from(i)] = true;
                }
            }
            // OSC 10 may go on to set 11 and 12 too.
            10..=12 => self.note_colours(n, rest),
            110..=112 => self.colours[usize::from(n - 110)] = true,
            _ => {}
        }
    }

    /// The palette entries an OSC 4 sets.
    fn note_palette(&mut self, rest: &[u8]) {
        // Pairs of index and colour; `?` asks, it doesn't set.
        let mut parts = rest.split(|&b| b == b';');
        while let (Some(i), Some(spec)) = (parts.next(), parts.next()) {
            if let Some(i) = number_of(i).filter(|&i| i < 256)
                && spec != b"?"
            {
                self.palette[usize::from(i)] = true;
            }
        }
    }

    /// The default colours an OSC 10, 11 or 12 (`n`) sets.
    fn note_colours(&mut self, n: u16, rest: &[u8]) {
        for (k, spec) in rest.split(|&b| b == b';').enumerate() {
            let which = usize::from(n - 10) + k;
            if which < 3 && spec != b"?" {
                self.colours[which] = true;
            }
        }
    }

    /// What a CSI sequence changes.
    fn note_csi(&mut self, t: &Token) {
        match t {
            Token::Csi { intermediates, last: b'q', .. } if intermediates == b" " => self.cursor = true,
            // DECSTR resets the palette and the cursor shape.
            Token::Csi { params, intermediates, last: b'p', .. } if intermediates == b"!" && params.is_empty() => {
                self.palette = [true; 256];
                self.cursor = true;
            }
            // XTPOPCOLORS.
            Token::Csi { intermediates, last: b'Q', .. } if intermediates == b"#" => {
                self.palette = [true; 256];
                self.colours = [true; 3];
            }
            // Set, reset, or restore a saved mode.
            Token::Csi { last: b'h' | b'l' | b'r', intermediates, .. } if intermediates.is_empty() => {
                self.note_modes(t)
            }
            _ => {}
        }
    }

    /// The cursor blinking and alternate scroll modes a set, reset or
    /// restore changes.
    fn note_modes(&mut self, t: &Token) {
        for mode in t.csi_params(b'?').unwrap_or_default() {
            match mode {
                12 => self.cursor = true,
                1007 => self.alt_scroll = true,
                _ => {}
            }
        }
    }
}

/// The person's look, as far as their terminal answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Own {
    /// Colour specs as the terminal gave them (`rgb:1e1e/1e1e/2e2e`).
    palette: Vec<Option<String>>,
    colours: [Option<String>; 3],
    /// The DECSCUSR number.
    cursor: Option<u16>,
    blinking: Option<bool>,
    alt_scroll: Option<bool>,
}

impl Default for Own {
    fn default() -> Self {
        Own { palette: vec![None; 256], colours: Default::default(), cursor: None, blinking: None, alt_scroll: None }
    }
}

/// What a token from the person's terminal was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// An answer to one of [`queries`].
    Ours,
    /// The answer to the last query: every other answer is in.
    Last,
    /// Not an answer: the person's keys.
    Keys,
}

impl Own {
    /// Take in `t` if it answers one of [`queries`].
    pub fn reply(&mut self, t: &Token) -> Reply {
        // A terminal always ends its answers; something cut short by the
        // next sequence is keys (Alt-] and what followed it, say).
        if matches!(t, Token::Str { ended: None, .. }) {
            return Reply::Keys;
        }
        if let Some((n, rest)) = t.osc() {
            return self.osc_reply(n, rest);
        }
        match t {
            // DECRPM: `CSI ? mode ; value $ y`.
            Token::Csi { intermediates, last: b'y', .. } if intermediates == b"$" => self.mode_reply(t),
            // DECRQSS's answer: `DCS 1 $ r Ps SP q ST`, or `DCS 0 $ r ST`.
            Token::Str { kind: b'P', body, cut: false, .. } if body.get(1..3) == Some(&b"$r"[..]) => {
                self.cursor_reply(body)
            }
            // Primary device attributes: `CSI ? ... c`.
            Token::Csi { params, intermediates, last: b'c', .. }
                if params.first() == Some(&b'?') && intermediates.is_empty() =>
            {
                Reply::Last
            }
            _ => Reply::Keys,
        }
    }

    /// Take in OSC `n`'s answer, its arguments `rest`: a palette entry, or
    /// a default colour.
    fn osc_reply(&mut self, n: u16, rest: &[u8]) -> Reply {
        let spec = |s: &[u8]| {
            let s = String::from_utf8_lossy(s).into_owned();
            (!s.is_empty() && s != "?" && s.bytes().all(|b| b.is_ascii_graphic())).then_some(s)
        };
        match n {
            4 => {
                let mut parts = rest.split(|&b| b == b';');
                while let (Some(i), Some(s)) = (parts.next(), parts.next()) {
                    if let (Some(i), Some(s)) = (number_of(i).filter(|&i| i < 256), spec(s)) {
                        self.palette[usize::from(i)] = Some(s);
                    }
                }
                Reply::Ours
            }
            10..=12 => {
                self.colours[usize::from(n - 10)] = spec(rest);
                Reply::Ours
            }
            _ => Reply::Keys,
        }
    }

    /// Take in DECRPM's answer: whether the cursor blinks, or alternate
    /// scroll is on.
    fn mode_reply(&mut self, t: &Token) -> Reply {
        if let Some(&[mode, value]) = t.csi_params(b'?').as_deref() {
            let set = match value {
                1 | 3 => Some(true),
                2 | 4 => Some(false),
                _ => None,
            };
            match mode {
                12 => self.blinking = set,
                1007 => self.alt_scroll = set,
                _ => {}
            }
            return Reply::Ours;
        }
        Reply::Keys
    }

    /// Take in DECRQSS's answer: the cursor shape.
    fn cursor_reply(&mut self, body: &[u8]) -> Reply {
        if let Some(ps) = body.strip_prefix(b"1$r").and_then(|b| b.strip_suffix(b" q")) {
            self.cursor = number_of(ps);
        }
        Reply::Ours
    }
}

/// What `yori attach` asks the person's terminal before it shows anything
/// of the program: every palette entry, the default colours, the cursor
/// blinking and alternate scroll modes, the cursor shape, and last the
/// primary device attributes, which nearly every terminal answers.
pub fn queries() -> Vec<u8> {
    let mut q = String::new();
    for i in 0..256 {
        q.push_str(&format!("\x1b]4;{i};?{ST}"));
    }
    q.push_str(&format!("\x1b]10;?{ST}\x1b]11;?{ST}\x1b]12;?{ST}"));
    q.push_str("\x1b[?12$p\x1b[?1007$p");
    q.push_str(&format!("\x1bP$q q{ST}"));
    q.push_str("\x1b[c");
    q.into_bytes()
}

/// Takes the answers to [`queries`] out of what the person's terminal
/// sends, until the last one is in (or [`Replies::finish`]).
#[derive(Debug)]
pub struct Replies {
    scan: Scan,
    /// Whether any answer has come.
    answered: bool,
    done: bool,
}

impl Default for Replies {
    fn default() -> Self {
        Replies { scan: Scan::keys(), answered: false, done: false }
    }
}

impl Replies {
    /// The person's keys in `bytes`, with the answers taken into `own`.
    /// An unfinished sequence at the end waits for the next call.
    pub fn filter(&mut self, bytes: &[u8], own: &mut Own) -> Vec<u8> {
        if self.done {
            return bytes.to_vec();
        }
        let mut keys = Vec::new();
        for t in self.scan.feed(bytes) {
            if self.done {
                keys.extend_from_slice(t.raw());
                continue;
            }
            match own.reply(&t) {
                Reply::Ours => self.answered = true,
                Reply::Last => (self.answered, self.done) = (true, true),
                Reply::Keys => keys.extend_from_slice(t.raw()),
            }
        }
        if self.done {
            keys.extend(self.scan.take_unfinished());
        }
        keys
    }

    /// Whether every answer is in.
    pub fn done(&self) -> bool {
        self.done
    }

    /// Whether the terminal has answered anything yet: one that has will
    /// send the rest, one that hasn't may never.
    pub fn answered(&self) -> bool {
        self.answered
    }

    /// Stop waiting for answers: what was held back, as keys.
    pub fn finish(mut self) -> Vec<u8> {
        self.scan.take_unfinished()
    }
}

/// The person's own look and what the program changed of it.
#[derive(Debug, Default)]
pub struct Look {
    pub own: Own,
    touched: Touched,
}

impl Look {
    /// Note what the program's output changes of the look.
    pub fn note(&mut self, tokens: &[Token]) {
        for t in tokens {
            self.touched.note(t);
        }
    }

    /// Bytes that put back what the program changed, each to the person's
    /// own value if their terminal told us, else to its default. Nothing is
    /// noted as changed afterwards.
    pub fn undo(&mut self) -> Vec<u8> {
        let touched = std::mem::take(&mut self.touched);
        let own = &self.own;
        let mut out = String::new();
        for (i, _) in touched.palette.iter().enumerate().filter(|(_, t)| **t) {
            match &own.palette[i] {
                Some(spec) => out.push_str(&format!("\x1b]4;{i};{spec}{ST}")),
                None => out.push_str(&format!("\x1b]104;{i}{ST}")),
            }
        }
        for (k, _) in touched.colours.iter().enumerate().filter(|(_, t)| **t) {
            match &own.colours[k] {
                Some(spec) => out.push_str(&format!("\x1b]{};{spec}{ST}", 10 + k)),
                None => out.push_str(&format!("\x1b]{}{ST}", 110 + k)),
            }
        }
        if touched.cursor {
            out.push_str(&format!("\x1b[{} q", own.cursor.unwrap_or(0)));
            match own.blinking {
                Some(true) => out.push_str("\x1b[?12h"),
                Some(false) => out.push_str("\x1b[?12l"),
                None => {}
            }
        }
        if touched.alt_scroll {
            out.push_str(if own.alt_scroll == Some(true) { "\x1b[?1007h" } else { "\x1b[?1007l" });
        }
        out.into_bytes()
    }
}

#[cfg(test)]
mod tests;
