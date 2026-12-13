//! Agents: its screen read as text, and keys typed as
//! an agent types them, encoded as the program's keyboard modes expect.

use super::Terminal;
use super::control::driving_who;
use super::people::Person;
use crate::link::InputTaken;
use anyhow::Result;
use std::time::Instant;
use yori_vt::Screen;

impl Terminal {
    /// Its screen as text: read under its lock when no
    /// history is asked for, else from a snapshot of it written out away
    /// from the lock (a long history takes a while), as history is.
    pub async fn text(&self, history: usize, person: Person) -> Result<yori_proto::ScreenText> {
        let (snapshot, mut text) = {
            let state = self.state.lock().unwrap();
            let (cols, rows) = state.screen.size();
            let text = yori_proto::ScreenText {
                lines: Vec::new(),
                history: Vec::new(),
                cursor: state.screen.cursor(),
                cols,
                rows,
                title: state.title.clone(),
                folder: state.folder.clone(),
                alternate: state.screen.alternate_screen(),
                // With the asker's own seen turn, as a
                // listing to them has it.
                agent: state
                    .listed_agent
                    .clone()
                    .map(|a| yori_proto::AgentInfo { seen: state.seen_told().get(&person).copied().unwrap_or(0), ..a }),
            };
            match history {
                0 => {
                    let plain = state.screen.plain(0)?;
                    return Ok(yori_proto::ScreenText { lines: plain.lines, ..text });
                }
                _ => (state.screen.snapshot()?, text),
            }
        };
        let plain = tokio::task::spawn_blocking(move || Screen::from_snapshot(&snapshot)?.plain(history)).await??;
        (text.lines, text.history) = (plain.lines, plain.history);
        Ok(text)
    }

    /// Type as an agent does (D26): `what`, encoded in its
    /// screen's modes now, as person `me` on connection `from`, never
    /// taking control. Delivered only while `me` drives it, or nobody does
    /// and `may_drive`; only once no person has typed into it for
    /// [`yori_proto::QUIET`] ([`Typed::NotYet`] says until when). Decided,
    /// encoded and handed to its holder under its lock, all at once, so
    /// nobody's keys land among it. Delivered, the turn it owes from here
    /// is noted ([`crate::agent::Records::asked`]) and listed at once.
    pub fn type_as_agent(&self, from: u64, me: Person, may_drive: bool, what: &AgentTyping) -> Typed {
        let mut state = self.state.lock().unwrap();
        if state.ended.is_some() || state.exiting || state.unreachable {
            return Typed::Refused(yori_proto::Refusal::Ended);
        }
        let lead = self.lead.lock().unwrap();
        if let Some(at) = lead.typed_at
            && at.elapsed() < yori_proto::QUIET
        {
            return Typed::NotYet(at + yori_proto::QUIET);
        }
        match state.driving() {
            Some(driver) if driver != me => {
                let Some(by) = driving_who(&state) else { return Typed::Refused(yori_proto::Refusal::Ended) };
                return Typed::Refused(yori_proto::Refusal::DrivenBy { by: by.told(me) });
            }
            Some(_) => {}
            None if !may_drive => return Typed::Refused(yori_proto::Refusal::NotAllowed),
            None => {}
        }
        let bytes = match what.encode(&state.screen) {
            Ok(bytes) => bytes,
            Err(e) => return Typed::Failed(format!("{e:#}")),
        };
        // Never held while the daemon reaches its holder again (an agent is
        // answered at once, and could never be told they were dropped):
        // refused, nothing typed, as while it is unreachable.
        match self.link().input_while_connected(self.holder_id, from, &bytes) {
            Some(InputTaken::Sent) => {}
            None => return Typed::Refused(yori_proto::Refusal::Ended),
            Some(_) => return Typed::Refused(yori_proto::Refusal::InputStopped),
        }
        drop(lead);
        if state.agent.asked() {
            state.listed_agent = state.agent.info();
            self.publish(&state);
        }
        Typed::Delivered
    }
}

/// What an agent types, encoded by the terminal's screen
/// in its modes as it is delivered.
#[derive(Debug, Clone)]
pub enum AgentTyping {
    /// Text pasted as the program asked (bracketed while it turned
    /// bracketed paste on), then Enter as a key of its own if `enter`.
    Text { text: String, enter: bool },
    /// Named keys, in order.
    Keys(Vec<yori_proto::KeyPress>),
}

impl AgentTyping {
    /// Its bytes, as `screen`'s program expects them now. Alt is Alt on
    /// every machine: a Mac's Option is Alt here too.
    pub(super) fn encode(&self, screen: &Screen) -> Result<Vec<u8>> {
        let mut keys = yori_vt::KeyEncoder::new()?;
        keys.set_option_as_alt(yori_vt::OptionAsAlt::Both);
        keys.set_modes_from(screen);
        let press = |keys: &mut yori_vt::KeyEncoder, k: &yori_proto::KeyPress| -> Result<Vec<u8>> {
            let (key, text) = vt_key(k.key);
            let mods = yori_vt::Mods {
                shift: k.shift.then_some(yori_vt::Side::Left),
                ctrl: k.ctrl.then_some(yori_vt::Side::Left),
                alt: k.alt.then_some(yori_vt::Side::Left),
                ..yori_vt::Mods::NONE
            };
            // What the key types on a US layout, Shift applied to a letter.
            let shifted = text.filter(|_| k.shift).map(|c| c.to_ascii_uppercase());
            let typed = shifted.or(text).map(String::from).unwrap_or_default();
            let consumed = if shifted.is_some_and(|c| c.is_ascii_uppercase()) {
                yori_vt::Mods::SHIFT
            } else {
                yori_vt::Mods::NONE
            };
            let event = yori_vt::KeyEvent {
                key,
                mods,
                consumed,
                text: &typed,
                unshifted: text,
                ..yori_vt::KeyEvent::press(key)
            };
            keys.encode(&event)
        };
        match self {
            AgentTyping::Text { text, enter } => {
                let mut bytes = screen.encode_paste(text);
                if *enter {
                    use yori_proto::{KeyPress, NamedKey};
                    let enter = KeyPress { key: NamedKey::Enter, ctrl: false, alt: false, shift: false };
                    bytes.extend(press(&mut keys, &enter)?);
                }
                Ok(bytes)
            }
            AgentTyping::Keys(list) => {
                let mut bytes = Vec::new();
                for k in list {
                    bytes.extend(press(&mut keys, k)?);
                }
                Ok(bytes)
            }
        }
    }
}

/// The physical key a [`yori_proto::NamedKey`] is on a US keyboard, and
/// the character it types there unshifted, if it types one.
fn vt_key(key: yori_proto::NamedKey) -> (yori_vt::Key, Option<char>) {
    use yori_proto::NamedKey as N;
    use yori_vt::Key as K;
    let named = match key {
        N::Enter => K::Enter,
        N::Escape => K::Escape,
        N::Tab => K::Tab,
        N::Space => return (K::Space, Some(' ')),
        N::Backspace => K::Backspace,
        N::Delete => K::Delete,
        N::Insert => K::Insert,
        N::Home => K::Home,
        N::End => K::End,
        N::PageUp => K::PageUp,
        N::PageDown => K::PageDown,
        N::Up => K::ArrowUp,
        N::Down => K::ArrowDown,
        N::Left => K::ArrowLeft,
        N::Right => K::ArrowRight,
        N::F(n) => {
            const F: [K; 12] = [K::F1, K::F2, K::F3, K::F4, K::F5, K::F6, K::F7, K::F8, K::F9, K::F10, K::F11, K::F12];
            return (F.get(usize::from(n).wrapping_sub(1)).copied().unwrap_or(K::Unidentified), None);
        }
        N::Char(c) => {
            const LETTERS: [K; 26] = [
                K::A,
                K::B,
                K::C,
                K::D,
                K::E,
                K::F,
                K::G,
                K::H,
                K::I,
                K::J,
                K::K,
                K::L,
                K::M,
                K::N,
                K::O,
                K::P,
                K::Q,
                K::R,
                K::S,
                K::T,
                K::U,
                K::V,
                K::W,
                K::X,
                K::Y,
                K::Z,
            ];
            const DIGITS: [K; 10] = [
                K::Digit0,
                K::Digit1,
                K::Digit2,
                K::Digit3,
                K::Digit4,
                K::Digit5,
                K::Digit6,
                K::Digit7,
                K::Digit8,
                K::Digit9,
            ];
            let key = match c {
                'a'..='z' => LETTERS[usize::from(c as u8 - b'a')],
                '0'..='9' => DIGITS[usize::from(c as u8 - b'0')],
                '`' => K::Backquote,
                '-' => K::Minus,
                '=' => K::Equal,
                '[' => K::BracketLeft,
                ']' => K::BracketRight,
                '\\' => K::Backslash,
                ';' => K::Semicolon,
                '\'' => K::Quote,
                ',' => K::Comma,
                '.' => K::Period,
                '/' => K::Slash,
                _ => K::Unidentified,
            };
            return (key, Some(c));
        }
    };
    (named, None)
}

/// How an agent's typing went ([`Terminal::type_as_agent`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Typed {
    /// It reached the program.
    Delivered,
    /// Someone typed into it lately: not before this.
    NotYet(Instant),
    /// Refused: nothing was typed.
    Refused(yori_proto::Refusal),
    /// It couldn't be encoded (the library failed): nothing was typed.
    Failed(String),
}
