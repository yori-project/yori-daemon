//! Splits a terminal byte stream into escape sequences and the text between
//! them, as it arrives: a sequence may be split across reads anywhere.
//!
//! `yori attach` reads the terminal's output with it (what the program
//! changes of the person's look, and what still reaches a cropped window)
//! and the replies the person's terminal sends to its queries. It agrees
//! with the terminal core (`crates/vt`) on where a sequence ends: an OSC
//! ends at BEL or at any ESC (ST, or the next sequence cutting it short),
//! and CAN or SUB abandon one.

/// The longest string sequence (OSC, DCS, APC, PM, SOS) kept whole; a
/// longer one's content is cut there (see [`Token::Str`]).
pub const MAX_STRING: usize = 64 * 1024;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;

/// One piece of the stream. `raw` is always the bytes it came from (for a
/// cut string sequence, only its start).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    /// Printable bytes (UTF-8 may be split between two of these).
    Text(Vec<u8>),
    /// A C0 control or DEL, outside a sequence or executed inside one.
    Control(u8),
    /// `ESC`, intermediates (0x20–0x2F), and a final byte.
    Esc { intermediates: Vec<u8>, last: u8, raw: Vec<u8> },
    /// `ESC [`: parameter bytes (digits, `;`, `:` and a private marker
    /// such as `?`, `>`, `=` or `<`), intermediates, and a final byte.
    Csi { params: Vec<u8>, intermediates: Vec<u8>, last: u8, raw: Vec<u8> },
    /// A string sequence: `kind` is `]` (OSC), `P` (DCS), `_` (APC), `^`
    /// (PM) or `X` (SOS). `body` is its content; `cut` if it was longer
    /// than [`MAX_STRING`] (then `body` and `raw` hold only its start).
    /// `ended` is how it ended: BEL or ST, or `None` when the next
    /// sequence's ESC cut it short.
    Str { kind: u8, body: Vec<u8>, cut: bool, ended: Option<Ender>, raw: Vec<u8> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ender {
    Bel,
    St,
}

impl Token {
    /// The bytes this token came from.
    pub fn raw(&self) -> &[u8] {
        match self {
            Token::Text(bytes) => bytes,
            Token::Control(b) => std::slice::from_ref(b),
            Token::Esc { raw, .. } | Token::Csi { raw, .. } | Token::Str { raw, .. } => raw,
        }
    }

    /// An OSC's number and the rest of its content after the `;`.
    pub fn osc(&self) -> Option<(u16, &[u8])> {
        let Token::Str { kind: b']', body, cut: false, .. } = self else { return None };
        let (number, rest) = match body.iter().position(|&b| b == b';') {
            Some(i) => (&body[..i], &body[i + 1..]),
            None => (&body[..], &[][..]),
        };
        Some((number_of(number)?, rest))
    }

    /// A CSI's parameters as numbers (an empty one is 0), if it has no
    /// private marker other than `marker` (0 for none).
    pub fn csi_params(&self, marker: u8) -> Option<Vec<u16>> {
        let Token::Csi { params, .. } = self else { return None };
        let digits = match params.first() {
            Some(&m @ (b'?' | b'>' | b'=' | b'<')) if m == marker => &params[1..],
            Some(b'?' | b'>' | b'=' | b'<') => return None,
            _ if marker != 0 => return None,
            _ => &params[..],
        };
        if digits.is_empty() {
            return Some(Vec::new());
        }
        // Sub-parameters (`4:3`) count as their first number.
        Some(
            digits
                .split(|&b| b == b';')
                .map(|p| number_of(p.split(|&b| b == b':').next().unwrap_or(&[])).unwrap_or(0))
                .collect(),
        )
    }
}

/// A decimal number of at most 5 digits (empty is 0).
pub fn number_of(digits: &[u8]) -> Option<u16> {
    if digits.len() > 5 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let n = digits.iter().fold(0u32, |n, &d| n * 10 + u32::from(d - b'0'));
    u16::try_from(n).ok()
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    Esc,
    Csi,
    Str(u8),
    /// An ESC inside a string sequence: it ends the string either way.
    StrEsc(u8),
}

/// The scanner. Feed it bytes in order; it returns the tokens they
/// complete and keeps an unfinished one for the next call.
///
/// [`Scan::keys`] reads what a person's terminal sends instead: their keys,
/// with answers to queries among them. A key is never a sequence a
/// terminal would carry on with across a control (Alt-Enter is ESC CR,
/// Alt-Backspace ESC DEL, Ctrl-] after Esc is ESC 0x1d), so there a control
/// or DEL ends the unfinished sequence: its bytes come out as they were,
/// then the control. Every byte comes out, in the order it came.
#[derive(Debug, Default)]
pub struct Scan {
    /// Reading keys (see above), not a program's output.
    keys: bool,
    state: State,
    raw: Vec<u8>,
    params: Vec<u8>,
    intermediates: Vec<u8>,
    body: Vec<u8>,
    cut: bool,
}

impl Scan {
    /// A scanner for what a person's terminal sends (see the type).
    pub fn keys() -> Self {
        Scan { keys: true, ..Scan::default() }
    }

    /// The bytes of the unfinished sequence, if any, given back as they
    /// were: for a person's keys that were only a lone ESC, say.
    pub fn take_unfinished(&mut self) -> Vec<u8> {
        let mut raw = std::mem::take(&mut self.raw);
        if matches!(self.state, State::StrEsc(_)) {
            raw.push(ESC);
        }
        self.reset();
        raw
    }

    fn reset(&mut self) {
        *self = Scan { keys: self.keys, ..Scan::default() };
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Token> {
        let mut out = Vec::new();
        let mut text = Vec::new();
        for &b in bytes {
            self.byte(b, &mut out, &mut text);
        }
        if !text.is_empty() {
            out.push(Token::Text(text));
        }
        out
    }

    fn byte(&mut self, b: u8, out: &mut Vec<Token>, text: &mut Vec<u8>) {
        let flush = |out: &mut Vec<Token>, text: &mut Vec<u8>| {
            if !text.is_empty() {
                out.push(Token::Text(std::mem::take(text)));
            }
        };
        match self.state {
            State::Ground => match b {
                ESC => {
                    flush(out, text);
                    self.start(b);
                }
                0x00..=0x1f | 0x7f => {
                    flush(out, text);
                    out.push(Token::Control(b));
                }
                _ => text.push(b),
            },
            State::Esc => match b {
                0x20..=0x2f => {
                    self.raw.push(b);
                    self.intermediates.push(b);
                }
                b'[' if self.intermediates.is_empty() => {
                    self.raw.push(b);
                    self.state = State::Csi;
                }
                b']' | b'P' | b'_' | b'^' | b'X' if self.intermediates.is_empty() => {
                    self.raw.push(b);
                    self.state = State::Str(b);
                }
                0x30..=0x7e => {
                    self.raw.push(b);
                    let intermediates = std::mem::take(&mut self.intermediates);
                    out.push(Token::Esc { intermediates, last: b, raw: std::mem::take(&mut self.raw) });
                    self.state = State::Ground;
                }
                _ => self.inside(b, out, text),
            },
            State::Csi => match b {
                0x30..=0x3f => {
                    self.raw.push(b);
                    self.params.push(b);
                }
                0x20..=0x2f => {
                    self.raw.push(b);
                    self.intermediates.push(b);
                }
                0x40..=0x7e => {
                    self.raw.push(b);
                    out.push(Token::Csi {
                        params: std::mem::take(&mut self.params),
                        intermediates: std::mem::take(&mut self.intermediates),
                        last: b,
                        raw: std::mem::take(&mut self.raw),
                    });
                    self.state = State::Ground;
                }
                _ => self.inside(b, out, text),
            },
            State::Str(kind) => match b {
                BEL if kind == b']' => {
                    self.raw.push(b);
                    self.end_str(kind, Some(Ender::Bel), out);
                }
                ESC => self.state = State::StrEsc(kind),
                0x18 | 0x1a => {
                    self.abandon(out);
                    out.push(Token::Control(b));
                }
                // Keys: a control ends it, and nothing is ever cut.
                0x00..=0x1f | 0x7f if self.keys => {
                    self.abandon(out);
                    self.byte(b, out, text);
                }
                _ if self.keys && self.body.len() >= MAX_STRING => {
                    self.abandon(out);
                    self.byte(b, out, text);
                }
                _ => {
                    if self.body.len() < MAX_STRING {
                        self.raw.push(b);
                        self.body.push(b);
                    } else {
                        self.cut = true;
                    }
                }
            },
            State::StrEsc(kind) => {
                if b == b'\\' {
                    self.raw.extend([ESC, b]);
                    self.end_str(kind, Some(Ender::St), out);
                } else {
                    self.end_str(kind, None, out);
                    self.start(ESC);
                    self.byte(b, out, text);
                }
            }
        }
    }

    /// A byte inside ESC or CSI that isn't part of it.
    fn inside(&mut self, b: u8, out: &mut Vec<Token>, text: &mut Vec<u8>) {
        if self.keys && matches!(b, 0x00..=0x1f | 0x7f) {
            // Keys: the sequence so far, then the control, in order.
            self.abandon(out);
            self.byte(b, out, text);
            return;
        }
        match b {
            ESC => {
                self.abandon(out);
                self.start(b);
            }
            0x18 | 0x1a => {
                self.abandon(out);
                out.push(Token::Control(b));
            }
            // Other controls are executed in the middle of a sequence.
            0x00..=0x1f => out.push(Token::Control(b)),
            0x7f => {}
            // Not a sequence after all: back to text.
            _ => {
                self.abandon(out);
                self.byte(b, out, text);
            }
        }
    }

    /// Give up on the unfinished sequence. Its bytes come out as text, so
    /// that a stream of keys keeps every byte (a terminal prints none of
    /// them, and nothing here prints text).
    fn abandon(&mut self, out: &mut Vec<Token>) {
        let raw = self.take_unfinished();
        if !raw.is_empty() {
            out.push(Token::Text(raw));
        }
    }

    fn start(&mut self, esc: u8) {
        self.reset();
        self.raw.push(esc);
        self.state = State::Esc;
    }

    fn end_str(&mut self, kind: u8, ended: Option<Ender>, out: &mut Vec<Token>) {
        out.push(Token::Str {
            kind,
            body: std::mem::take(&mut self.body),
            cut: std::mem::take(&mut self.cut),
            ended,
            raw: std::mem::take(&mut self.raw),
        });
        self.state = State::Ground;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(chunks: &[&[u8]]) -> Vec<Token> {
        let mut scan = Scan::default();
        let mut out: Vec<Token> = chunks.iter().flat_map(|c| scan.feed(c)).collect();
        // Text split across chunks is one run.
        out.dedup_by(|b, a| match (a, b) {
            (Token::Text(a), Token::Text(b)) => {
                a.extend_from_slice(b);
                true
            }
            _ => false,
        });
        out
    }

    #[test]
    fn splits_text_and_sequences() {
        let all: &[u8] = b"hi\x1b[1;31mred\x1b]2;title\x07\r\n\x1b=\x1bP$q q\x1b\\\x1b]4;1;?\x1b\\";
        let t = tokens(&[all]);
        assert_eq!(t[0], Token::Text(b"hi".to_vec()));
        assert_eq!(t[1].csi_params(0), Some(vec![1, 31]));
        assert_eq!(t[2], Token::Text(b"red".to_vec()));
        assert_eq!(t[3].osc(), Some((2, &b"title"[..])));
        assert_eq!(t[4], Token::Control(b'\r'));
        assert_eq!(t[5], Token::Control(b'\n'));
        assert!(matches!(&t[6], Token::Esc { last: b'=', .. }));
        assert!(matches!(&t[7], Token::Str { kind: b'P', body, ended: Some(Ender::St), .. } if body == b"$q q"));
        assert_eq!(t[8].osc(), Some((4, &b"1;?"[..])));
        // The raw bytes are the stream again.
        assert_eq!(t.iter().flat_map(|t| t.raw().to_vec()).collect::<Vec<u8>>(), all);
    }

    #[test]
    fn a_sequence_split_anywhere_comes_out_the_same() {
        let all: &[u8] = b"a\x1b[?1007;2$y\x1b]11;rgb:1/2/3\x1b\\b\x1bP1$r2 q\x1b\\";
        let whole = tokens(&[all]);
        for cut in 0..all.len() {
            let (x, y) = all.split_at(cut);
            assert_eq!(tokens(&[x, y]), whole, "cut at {cut}");
        }
        let bytes: Vec<&[u8]> = all.chunks(1).collect();
        assert_eq!(tokens(&bytes), whole);
    }

    #[test]
    fn any_esc_ends_an_osc_and_can_abandons_one() {
        let all: &[u8] = b"\x1b]2;cut\x1b[0m\x1b]2;gone\x18x\x1b\xc3\xa9";
        let t = tokens(&[all]);
        assert!(matches!(&t[0], Token::Str { ended: None, body, .. } if body == b"2;cut"));
        assert_eq!(t[1].csi_params(0), Some(vec![0]));
        // An abandoned sequence's bytes come back as text, so keys keep them.
        assert_eq!(t[2], Token::Text(b"\x1b]2;gone".to_vec()));
        assert_eq!(t[3], Token::Control(0x18));
        assert_eq!(t[4], Token::Text("x\x1b\u{e9}".as_bytes().to_vec()));
        assert_eq!(t.iter().flat_map(|t| t.raw().to_vec()).collect::<Vec<u8>>(), all);
    }

    #[test]
    fn a_long_string_is_cut() {
        let mut long = b"\x1b]52;c;".to_vec();
        long.extend(std::iter::repeat_n(b'Q', MAX_STRING + 10));
        long.extend(b"\x07ok");
        let t = tokens(&[&long]);
        assert!(matches!(&t[0], Token::Str { cut: true, body, .. } if body.len() == MAX_STRING));
        assert_eq!(t[0].osc(), None);
        assert_eq!(t[1], Token::Text(b"ok".to_vec()));
    }

    /// What comes out of reading `chunks` as keys, byte for byte.
    fn keys_out(chunks: &[&[u8]]) -> Vec<u8> {
        let mut scan = Scan::keys();
        let mut out: Vec<u8> = chunks.iter().flat_map(|c| scan.feed(c)).flat_map(|t| t.raw().to_vec()).collect();
        out.extend(scan.take_unfinished());
        out
    }

    #[test]
    fn keys_keep_every_byte_in_order() {
        // A, Alt-Enter, B, Alt-Backspace, C, Esc, Ctrl-] d, D.
        let keys: &[&[u8]] = &[b"A", b"\x1b\r", b"B", b"\x1b\x7f", b"C", b"\x1b", b"\x1dd", b"D"];
        assert_eq!(keys_out(keys), keys.concat());
        assert_eq!(keys_out(&[&keys.concat()]), keys.concat());
        let mut scan = Scan::keys();
        let t: Vec<Token> = keys.iter().flat_map(|k| scan.feed(k)).collect();
        // Ctrl-] is its own control, not part of a sequence.
        assert!(t.contains(&Token::Control(0x1d)), "{t:?}");
        // Controls inside a CSI, an OSC or a DCS, and a long OSC.
        for k in [&b"\x1b[1;\x03x"[..], b"\x1b]2;ab\x1dd", b"\x1bPq\x7f", b"\x1b]x\x1b"] {
            assert_eq!(keys_out(&[k]), k, "{k:?}");
        }
        let mut long = b"\x1b]".to_vec();
        long.extend(std::iter::repeat_n(b'x', MAX_STRING + 5));
        long.push(0x07);
        assert_eq!(keys_out(&[&long]), long);
    }

    #[test]
    fn private_markers_and_sub_parameters() {
        let t = tokens(&[b"\x1b[?1;1007h\x1b[>4;2m\x1b[4:3m\x1b[ q"]);
        assert_eq!(t[0].csi_params(b'?'), Some(vec![1, 1007]));
        assert_eq!(t[0].csi_params(0), None);
        assert_eq!(t[1].csi_params(b'>'), Some(vec![4, 2]));
        assert_eq!(t[2].csi_params(0), Some(vec![4]));
        assert!(matches!(&t[3], Token::Csi { intermediates, last: b'q', .. } if intermediates == b" "));
    }
}
