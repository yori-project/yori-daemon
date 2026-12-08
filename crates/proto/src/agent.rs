//! A terminal's own status record, as its channel and its listing say it.

use crate::program::unsafe_char;
use crate::{TITLE_EVERY, shape};
use serde::{Deserialize, Serialize};

/// A terminal's own status record, as its daemon keeps it: what its program
/// last said about itself, never its sub-tasks' records, and never the text it
/// sent (`title`, `msg`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStatus {
    /// What it says it is doing; `None` once it has no record (it never
    /// reported, cleared its records, or exited).
    pub state: Option<AgentState>,
    /// What it needs, when blocked and it said.
    pub needs: Option<AgentNeeds>,
    /// The program's stable name (`cargo`), if it gave one.
    pub app: Option<String>,
    /// Its **turns**: how many times its state has left `working` since
    /// it started.
    pub turn: u64,
    /// A change as it happened (`true`), or how it was when the channel
    /// opened or caught up (`false`): only a live change makes a sound.
    pub live: bool,
}

/// What an agent says it is doing (agents.md, Status reporting).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AgentState {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
}

/// What a blocked agent needs from a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AgentNeeds {
    Permission,
    Question,
    Auth,
}

/// A terminal's own status record in its listing: what
/// its program last said about itself, never its sub-tasks' records, for
/// everyone who may see the terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentInfo {
    /// What it says it is doing.
    pub state: AgentState,
    /// What it needs, when blocked and it said.
    pub needs: Option<AgentNeeds>,
    /// The program's stable name (`cargo`), if it gave one.
    pub app: Option<String>,
    /// Its short label for people, if it gave one: at most
    /// [`MAX_AGENT_TITLE`] characters ([`agent_text`]).
    pub title: Option<String>,
    /// Its line for people (what it is doing, or needs), if it gave one:
    /// at most [`MAX_AGENT_MSG`] characters ([`agent_text`]).
    pub msg: Option<String>,
    /// How far along it says it is, 0 to 100, if it said.
    pub progress: Option<u8>,
    /// Its **turns**: how many times its state has left `working` since
    /// it started, as [`AgentStatus::turn`].
    pub turn: u64,
    /// How many seconds its state has held, by its machine's clock as the
    /// listing is sent (as [`InviteInfo::expires_in`](crate::InviteInfo::expires_in)): a client counts on
    /// from when it was told, never by comparing clocks. A planned restart
    /// carries it on.
    pub since: u64,
    /// The highest of its turns the receiving connection's person has
    /// **seen**: filled for each receiver, as
    /// [`Person::you`](crate::Person::you) is, and never anyone else's. Turns past it ended
    /// unseen by them. 0 before they have seen any. Kept by the daemon
    /// across restarts and crashes. [`SEEN_SINCE`](crate::SEEN_SINCE), in the other side's
    /// shape: 0 from an older daemon.
    #[serde(default, skip_serializing_if = "shape::before_seen", deserialize_with = "shape::since_seen")]
    pub seen: u64,
    /// Its turns when a `Send`, `Keys` or a helper's task was last
    /// delivered to it: a turn owed since is one past this.
    /// `None` if it never was. [`ORCHESTRATE_SINCE`](crate::ORCHESTRATE_SINCE), in the other side's
    /// shape.
    #[serde(default, skip_serializing_if = "shape::before_orchestrate", deserialize_with = "shape::since_orchestrate")]
    pub asked_at: Option<u64>,
    /// Its own state has changed since it was last asked:
    /// a `blocked` or `error` from before then is what the asking answered,
    /// not news. False if it never was. [`ORCHESTRATE_SINCE`](crate::ORCHESTRATE_SINCE), in the other
    /// side's shape.
    #[serde(default, skip_serializing_if = "shape::before_orchestrate", deserialize_with = "shape::since_orchestrate")]
    pub moved_since_asked: bool,
}

/// The most characters of a status report's `title` a daemon keeps and
/// sends.
pub const MAX_AGENT_TITLE: usize = 120;

/// The most characters of a status report's `msg` a daemon keeps and
/// sends.
pub const MAX_AGENT_MSG: usize = 300;

/// What ends a status report's text that was cut to its bound.
pub const AGENT_TEXT_CUT: char = '…';

/// A terminal's agent status changes its listing at most this often: a
/// program that flips states in a loop sends every subscriber at most one
/// event per terminal per this long, the latest, and nothing while quiet. The
/// same pace as titles ([`TITLE_EVERY`]), and the same timer.
pub const AGENT_LIST_EVERY: std::time::Duration = TITLE_EVERY;

/// A status report's `title` or `msg` as a daemon keeps it:
/// every control character and every format character dropped (they are
/// invisible, or make a line read as something else), cut on a character
/// at `max` characters, its last then [`AGENT_TEXT_CUT`]. `None` if
/// nothing is left.
pub fn agent_text(text: &str, max: usize) -> Option<String> {
    let kept: String = text.chars().filter(|&c| !unsafe_char(c)).collect();
    let kept = kept.trim();
    if kept.is_empty() || max == 0 {
        return None;
    }
    if kept.chars().count() <= max {
        return Some(kept.to_string());
    }
    let mut out: String = kept.chars().take(max - 1).collect::<String>().trim_end().to_string();
    out.push(AGENT_TEXT_CUT);
    Some(out)
}
