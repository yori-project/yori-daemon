//! Orchestration: what an agent's `yori run`, `send`,
//! `keys`, `read` and `wait` share with every other client, so they can't
//! disagree (D27). The daemon decides who may do what and keeps the facts
//! (the caller's terminal, each helper's parent, the turn a terminal was
//! last asked at); this is the plumbing on top: key names read as
//! `keys.toml` spells them, refusals as values, and when a wait is over,
//! decided from the listing's events alone (no polling, no request of
//! its own).

mod requests;

use crate::{Agent, AgentNeeds, AgentState, Person, Terminal, TerminalId, TerminalState};
use std::path::PathBuf;
use yori_proto as proto;

/// A helper to start ([`crate::Client::run`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// Its name in the session (only numbered when `None`).
    pub name: Option<String>,
    /// The program and its arguments: never empty.
    pub command: Vec<String>,
    /// Where it starts: absolute (the daemon's home when `None`).
    pub folder: Option<PathBuf>,
    /// It keeps running when its parent's program ends.
    pub outlive: bool,
}

/// A terminal as orchestration names it: its id and its address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    /// Which terminal; never changes.
    pub id: TerminalId,
    /// `session/name`, or `session/number`.
    pub address: String,
}

/// A helper started, and its parent ([`crate::Client::run`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    /// The helper.
    pub helper: Placed,
    /// The terminal it is a helper of: the one the call came from.
    pub parent: Placed,
}

/// Why the daemon refused an orchestration request,
/// as the value it sent: the command line and the app word it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// No terminal by that address that this client may see.
    NotFound,
    /// This client's person may not do that there (a Viewer typing).
    NotAllowed,
    /// Someone else drives the terminal: nothing was typed.
    DrivenBy(Person),
    /// Someone kept typing into it for 30 s: nothing was typed.
    Busy,
    /// Its program has ended, or its holder isn't answering.
    Ended,
    /// Its input is refused for now: nothing was typed.
    InputStopped,
    /// `run` from outside every terminal of the machine: a helper belongs
    /// to the terminal it starts from.
    NotInTerminal,
    /// The parent, or its session, has this many running helpers already.
    TooManyHelpers(u32),
}

impl Refusal {
    /// Its value in `--json`: snake case.
    pub fn why(&self) -> &'static str {
        match self {
            Refusal::NotFound => "not_found",
            Refusal::NotAllowed => "not_allowed",
            Refusal::DrivenBy(_) => "driven_by",
            Refusal::Busy => "busy",
            Refusal::Ended => "ended",
            Refusal::InputStopped => "input_stopped",
            Refusal::NotInTerminal => "not_in_terminal",
            Refusal::TooManyHelpers(_) => "too_many",
        }
    }

    /// In words, about the terminal at `address`.
    pub fn words(&self, address: &str) -> String {
        match self {
            Refusal::NotFound => format!("no terminal {address} that you may see"),
            Refusal::NotAllowed => format!("you may only watch {address}: nothing was sent"),
            Refusal::DrivenBy(by) if by.is_you => format!("you drive {address} from another window: nothing was sent"),
            Refusal::DrivenBy(by) => format!("{} drives {address}: nothing was sent", by.name),
            Refusal::Busy => format!("someone is typing in {address}: nothing was sent"),
            Refusal::Ended => format!("{address} has ended or isn't answering: nothing was sent"),
            Refusal::InputStopped => format!("{address} isn't taking input for now: nothing was sent"),
            Refusal::NotInTerminal => "yori run starts a helper of the terminal it runs in; use yori new".into(),
            Refusal::TooManyHelpers(most) => format!("there are {most} helpers running already"),
        }
    }

    pub(crate) fn from_wire(r: proto::Refusal) -> Option<Refusal> {
        Some(match r {
            proto::Refusal::NotFound => Refusal::NotFound,
            proto::Refusal::NotAllowed => Refusal::NotAllowed,
            proto::Refusal::DrivenBy { by } => Refusal::DrivenBy(crate::v17::attachment::person(by)),
            proto::Refusal::Busy => Refusal::Busy,
            proto::Refusal::Ended => Refusal::Ended,
            proto::Refusal::InputStopped => Refusal::InputStopped,
            proto::Refusal::NotInTerminal => Refusal::NotInTerminal,
            proto::Refusal::TooManyHelpers { most } => Refusal::TooManyHelpers(most),
            // A refusal of what this module never asks.
            proto::Refusal::NotNow { .. }
            | proto::Refusal::Watched { .. }
            | proto::Refusal::NotThere { .. }
            | proto::Refusal::Unreachable
            | proto::Refusal::AlreadyExists { .. }
            | proto::Refusal::NotEmpty { .. } => return None,
        })
    }
}

/// Keys to press ([`crate::Client::keys`]), read from their
/// names. The daemon encodes them in the terminal's modes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keys(pub(crate) Vec<proto::KeyPress>);

/// The keys `keys.toml` names besides a character's own.
const NAMED: &[(&str, proto::NamedKey)] = &[
    ("enter", proto::NamedKey::Enter),
    ("escape", proto::NamedKey::Escape),
    ("esc", proto::NamedKey::Escape),
    ("tab", proto::NamedKey::Tab),
    ("space", proto::NamedKey::Space),
    ("backspace", proto::NamedKey::Backspace),
    ("delete", proto::NamedKey::Delete),
    ("insert", proto::NamedKey::Insert),
    ("home", proto::NamedKey::Home),
    ("end", proto::NamedKey::End),
    ("pageup", proto::NamedKey::PageUp),
    ("pagedown", proto::NamedKey::PageDown),
    ("up", proto::NamedKey::Up),
    ("down", proto::NamedKey::Down),
    ("left", proto::NamedKey::Left),
    ("right", proto::NamedKey::Right),
];

impl Keys {
    /// The keys `names` name, in `keys.toml`'s spelling:
    /// a named key (`enter`, `esc`, `tab`, `backspace`, `up`, `pageup`,
    /// `f5`, `space`), or a character of a US keyboard (`a`, `1`, `[`),
    /// each after any of `ctrl-`, `alt-` and `shift-` (`ctrl-c`,
    /// `shift-tab`, `ctrl--` for Ctrl and minus). Case doesn't matter. An
    /// unknown one refuses them all, saying which.
    pub fn parse<S: AsRef<str>>(names: &[S]) -> Result<Keys, String> {
        if names.len() > proto::MAX_KEYS {
            return Err(format!("at most {} keys at once", proto::MAX_KEYS));
        }
        names.iter().map(|n| key(n.as_ref())).collect::<Result<_, _>>().map(Keys)
    }

    /// How many keys.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// There are none.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// One key from its name ([`Keys::parse`]).
fn key(name: &str) -> Result<proto::KeyPress, String> {
    let unknown = || {
        format!(
            "there is no key {name:?}: nothing was sent (keys are named as keys.toml names them: enter, esc, up, f5, ctrl-c)"
        )
    };
    let lower = name.trim().to_ascii_lowercase();
    let (mods, key) = modifiers_and_key(&lower);
    let mut press = proto::KeyPress { key: proto::NamedKey::Enter, ctrl: false, alt: false, shift: false };
    for m in mods.split('-').filter(|m| !m.is_empty()) {
        match m {
            "ctrl" => press.ctrl = true,
            "alt" | "option" => press.alt = true,
            "shift" => press.shift = true,
            _ => return Err(unknown()),
        }
    }
    press.key = named_key(&key).ok_or_else(unknown)?;
    if !press.key.is_valid() {
        return Err(unknown());
    }
    Ok(press)
}

/// A key's name cut into its modifiers (each ending `-`) and the key:
/// `ctrl--` is Ctrl and minus.
fn modifiers_and_key(lower: &str) -> (String, String) {
    match lower.strip_suffix("--") {
        Some(mods) => (mods.to_string(), "-".to_string()),
        None => match lower.rsplit_once('-') {
            Some((mods, key)) if !key.is_empty() => (format!("{mods}-"), key.to_string()),
            _ => (String::new(), lower.to_string()),
        },
    }
}

/// The key `key` names, without modifiers: a named one, a character, or
/// a function key (`f5`).
fn named_key(key: &str) -> Option<proto::NamedKey> {
    if let Some((_, k)) = NAMED.iter().find(|(n, _)| *n == key) {
        return Some(*k);
    }
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(proto::NamedKey::Char(c)),
        (Some('f'), Some(_)) => key[1..].parse::<u8>().ok().map(proto::NamedKey::F),
        _ => None,
    }
}

/// A terminal's screen as text ([`crate::Client::read`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenText {
    /// Its visible lines, top first.
    pub lines: Vec<String>,
    /// The newest lines of its history before them, oldest first.
    pub history: Vec<String>,
    /// The cursor's column and row, 0-based.
    pub cursor: (u16, u16),
    /// Its size.
    pub cols: u16,
    /// Its size.
    pub rows: u16,
    /// The title its program set.
    pub title: Option<String>,
    /// Its folder, as its listing says.
    pub folder: Option<String>,
    /// A program is on the alternate screen.
    pub alternate: bool,
    /// Its program's own status, as its listing says it.
    pub agent: Option<crate::Agent>,
}

/// How a wait on one terminal ended, or where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waited {
    /// It isn't working, and a turn owed since it was last asked has ended
    /// (`done` or `idle`).
    Finished,
    /// It needs a person: blocked, and what for if it said.
    NeedsYou(Option<AgentNeeds>),
    /// It reports `error`.
    Failed,
    /// Its program ended, with its code if it had one (or was lost, or
    /// left the listing).
    Exited(Option<u32>),
    /// Not settled when the wait timed out.
    TimedOut,
}

impl Waited {
    /// Its exit code at the command line.
    pub fn code(&self) -> i32 {
        match self {
            Waited::Finished => 0,
            Waited::NeedsYou(_) => 3,
            Waited::Failed => 4,
            Waited::Exited(_) => 5,
            Waited::TimedOut => 124,
        }
    }

    /// Its `outcome` in `--json`.
    pub fn outcome(&self) -> &'static str {
        match self {
            Waited::Finished => "finished",
            Waited::NeedsYou(_) => "needs_you",
            Waited::Failed => "failed",
            Waited::Exited(_) => "exited",
            Waited::TimedOut => "timed_out",
        }
    }

    /// How urgent, for several terminals' one outcome: the most urgent
    /// wins (needs you, failed, timed out, exited, finished).
    fn rank(&self) -> u8 {
        match self {
            Waited::NeedsYou(_) => 4,
            Waited::Failed => 3,
            Waited::TimedOut => 2,
            Waited::Exited(_) => 1,
            Waited::Finished => 0,
        }
    }

    /// It ends a wait on several terminals at once: one needing a person.
    pub fn ends_every_wait(&self) -> bool {
        matches!(self, Waited::NeedsYou(_) | Waited::Failed)
    }
}

/// Whether a wait on `t` is over, from its listing alone:
/// it needs you (blocked) or failed (error) since it was last asked, or its
/// program ended; or it reports a state other than `working` and a turn has
/// ended since it was last asked (`asked_at`; any turn, if it never was).
/// `None` while it isn't. A program that doesn't report is waited on until
/// it ends.
pub fn settled(t: &Terminal) -> Option<Waited> {
    match &t.state {
        TerminalState::Exited { code, .. } => return Some(Waited::Exited(*code)),
        TerminalState::Lost | TerminalState::LostKept => return Some(Waited::Exited(None)),
        TerminalState::Running | TerminalState::Unreachable => {}
    }
    agent_settled(t.agent.as_ref()?)
}

/// Whether a wait on a running terminal is over, from its agent status.
fn agent_settled(a: &Agent) -> Option<Waited> {
    // A `blocked` or `error` from before it was last asked is what the
    // asking answered: news only once its state has moved since.
    let news = a.asked_at.is_none() || a.moved_since_asked;
    match a.state {
        AgentState::Blocked if news => Some(Waited::NeedsYou(a.needs)),
        AgentState::Error if news => Some(Waited::Failed),
        AgentState::Blocked | AgentState::Error => None,
        AgentState::Working => None,
        // A turn ended since it was asked; or its state moved from what it
        // was then (a `blocked` answered straight into `done`, with no
        // `working` between, ends no turn).
        AgentState::Done | AgentState::Idle => {
            let owed = a.asked_at.map_or(0, |at| at.saturating_add(1));
            (a.turn >= owed || a.moved_since_asked).then_some(Waited::Finished)
        }
    }
}

/// The one outcome of a wait on several terminals: the most urgent of
/// theirs ([`Waited`]'s order).
pub fn overall<'a>(each: impl IntoIterator<Item = &'a Waited>) -> Waited {
    each.into_iter().max_by_key(|w| w.rank()).cloned().unwrap_or(Waited::Finished)
}

/// It reports its status (an agent by the status protocol): a wait on it
/// can end on a turn; on any other, only when it ends.
pub fn reports(t: &Terminal) -> bool {
    t.agent.is_some()
}

#[cfg(test)]
mod tests;
