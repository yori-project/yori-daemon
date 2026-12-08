//! An answering terminal for a CLI person: it answers what is asked of a
//! real terminal, as `yori attach` asks about the person's look: each palette
//! entry (OSC 4), the default colours (OSC 10/11/12), a mode's setting
//! (DECRQM), the cursor style (DECRQSS) and the primary device attributes
//! (DA1). Real terminals answer; the harness's own terminal (`crates/vt`)
//! doesn't, so without this nothing in a scenario would ever answer.
//!
//! Answers can be slow, as over a slow link: the first one a window gives
//! comes `first` after it was asked, every later one `rest` after it was
//! asked, always in the order asked. They are written to the window's PTY
//! like keys, on the window's own writer, so they and the person's keys
//! arrive in the order they were sent.

use std::time::Duration;

/// How an answering terminal times its answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answering {
    /// After how long the first answer a window gives is sent.
    pub first: Duration,
    /// After how long every later answer is sent (each from when it was asked).
    pub rest: Duration,
}

/// One answer to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Answer {
    pub bytes: Vec<u8>,
    /// It answers the primary device attributes, the last thing yori asks.
    pub last: bool,
}

/// The longest sequence looked at; a longer one isn't a question.
const MAX_SEQUENCE: usize = 256;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    Esc,
    Csi,
    Str,
    StrEsc,
}

/// Finds the questions in a window's output, however reads split it.
#[derive(Debug, Default)]
pub(crate) struct Questions {
    state: State,
    seq: Vec<u8>,
}

impl Questions {
    /// The answers to the questions that end in `bytes`, in order.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Answer> {
        let mut out = Vec::new();
        for &b in bytes {
            self.byte(b, &mut out);
        }
        out
    }

    fn byte(&mut self, b: u8, out: &mut Vec<Answer>) {
        if self.seq.len() > MAX_SEQUENCE {
            *self = Questions::default();
        }
        match (self.state, b) {
            (_, 0x18 | 0x1a) => *self = Questions::default(),
            (State::StrEsc, b'\\') => {
                out.extend(answer(&self.seq));
                *self = Questions::default();
            }
            (State::Str, 0x07) => {
                out.extend(answer(&self.seq));
                *self = Questions::default();
            }
            (State::Str, 0x1b) => self.state = State::StrEsc,
            (State::Str, _) => self.seq.push(b),
            (State::Csi, 0x40..=0x7e) => {
                self.seq.push(b);
                out.extend(answer(&self.seq));
                *self = Questions::default();
            }
            (State::Csi, 0x20..=0x3f) => self.seq.push(b),
            (State::Esc, b'[') => {
                self.seq.push(b);
                self.state = State::Csi;
            }
            (State::Esc, b']' | b'P') => {
                self.seq.push(b);
                self.state = State::Str;
            }
            (_, 0x1b) => {
                // Ends whatever was going on, and starts afresh.
                if self.state == State::StrEsc {
                    out.extend(answer(&self.seq));
                }
                *self = Questions { state: State::Esc, seq: vec![0x1b] };
            }
            (State::Ground, _) => {}
            (State::StrEsc, _) => {
                out.extend(answer(&self.seq));
                *self = Questions::default();
            }
            (State::Esc | State::Csi, _) => *self = Questions::default(),
        }
    }
}

/// The answer to one sequence (`ESC` and what followed, without a string
/// terminator), if it asks something this terminal answers.
fn answer(seq: &[u8]) -> Option<Answer> {
    let text = std::str::from_utf8(seq.get(2..)?).ok()?;
    let reply = |s: String| Some(Answer { bytes: s.into_bytes(), last: false });
    match seq.get(1)? {
        b'[' => match text {
            "c" | "0c" => Some(Answer { bytes: b"\x1b[?62;22c".to_vec(), last: true }),
            _ => {
                let mode = text.strip_prefix('?')?.strip_suffix("$p")?;
                mode.parse::<u16>().ok()?;
                reply(format!("\x1b[?{mode};2$y"))
            }
        },
        b']' => {
            if let Some(index) = text.strip_prefix("4;").and_then(|r| r.strip_suffix(";?")) {
                let i = index.parse::<u8>().ok()?;
                return reply(format!("\x1b]4;{i};rgb:{i:02x}/{:02x}/80\x1b\\", 255 - i));
            }
            let n = text.strip_suffix(";?")?;
            matches!(n, "10" | "11" | "12").then_some(())?;
            reply(format!("\x1b]{n};rgb:{n}/{n}/{n}\x1b\\"))
        }
        b'P' if text == "$q q" => reply("\x1bP1$r2 q\x1b\\".into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_what_yori_asks_in_order_however_it_is_split() {
        let asked =
            b"\x1b]4;0;?\x1b\\\x1b]4;255;?\x07\x1b]11;?\x1b\\\x1b[?1007$p\x1bP$q q\x1b\\text \x1b[1m\x1b]2;x\x07\x1b[c";
        let want: Vec<Vec<u8>> = vec![
            b"\x1b]4;0;rgb:00/ff/80\x1b\\".to_vec(),
            b"\x1b]4;255;rgb:ff/00/80\x1b\\".to_vec(),
            b"\x1b]11;rgb:11/11/11\x1b\\".to_vec(),
            b"\x1b[?1007;2$y".to_vec(),
            b"\x1bP1$r2 q\x1b\\".to_vec(),
            b"\x1b[?62;22c".to_vec(),
        ];
        for cut in 0..=asked.len() {
            let mut q = Questions::default();
            let (x, y) = asked.split_at(cut);
            let got: Vec<Answer> = q.feed(x).into_iter().chain(q.feed(y)).collect();
            assert_eq!(got.iter().map(|a| a.bytes.clone()).collect::<Vec<_>>(), want, "cut at {cut}");
            assert_eq!(got.iter().filter(|a| a.last).count(), 1);
        }
    }
}
