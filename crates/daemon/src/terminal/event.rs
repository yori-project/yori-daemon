//! What a terminal tells those watching it: its events, a notice for one
//! watcher, an outcome told as a value, how its program ended, and what a
//! member gets on joining or when redrawn after falling behind.

use super::control::How;
use super::people::Who;
use super::redraws::{PendingHistory, Redraw};
use super::watching::Seen;
use bytes::Bytes;
use std::sync::Arc;
use tokio::sync::broadcast;
use yori_proto::AskOutcome;

#[derive(Clone, Debug)]
pub enum Event {
    /// Shared by every receiver: one copy, however many are watching.
    Output(Bytes),
    /// Who is here, as every watcher is told it: each receiver's own
    /// people marked `you` ([`Seen::to`]).
    Presence(Arc<Seen>),
    /// Control moved, and how: to every watcher, after
    /// the presence that shows it.
    ControlMoved {
        from: Option<Who>,
        to: Option<Who>,
        how: How,
    },
    ControlRequested {
        by: u64,
        to: u64,
    },
    /// For member `to` alone: their ask ended, or moved to a new driver,
    /// and how; `said` is who said "Not now", for a
    /// `TurnedDown`.
    AskEnded {
        to: u64,
        outcome: AskOutcome,
        said: Option<Who>,
    },
    /// For member `to`, the driver, alone: `by`'s ask of them ended, and
    /// how; its card goes. `said` as for `AskEnded`.
    AskWithdrawn {
        to: u64,
        by: u64,
        outcome: AskOutcome,
        said: Option<Who>,
    },
    Exited {
        code: Option<u32>,
    },
    /// The holder stopped without saying how the program ended.
    Lost,
    /// Output was missed (the holder no longer had it): the screen is now approximate.
    Approximate,
    /// The terminal is **unreachable**: its holder still listens but isn't
    /// answering. The program may still run; nothing reaches it until the
    /// holder answers again, which the daemon keeps trying.
    Unreachable,
    /// A notice for member `to` alone: its input is taken again, or its
    /// keys go nowhere. A version 20 client is told it as
    /// a value; an older one is told the first in words (an `Error`
    /// without an id), and nothing of the second.
    Notice {
        to: u64,
        notice: Notice,
    },
    /// Its program's own status changed: `live`.
    Agent(yori_proto::AgentStatus),
    /// Its PTY line-discipline input mode changed.
    InputMode(yori_proto::InputMode),
    /// It was taken into a private session: every watcher
    /// not in `stay` no longer watches it, and its channel's forwarder
    /// passes nothing more on (the daemon closes that channel, saying
    /// nothing of why). Sent under its lock before control ends with the
    /// move and before anything of it in its new session, so nothing from
    /// then on reaches them.
    TakenPrivate {
        stay: Arc<std::collections::BTreeSet<u64>>,
    },
    /// For connection `to` alone: its live microphone stream stopped.
    MicStopped {
        to: u64,
        reason: yori_proto::mic::MicStopReason,
    },
    /// Whether `yori mic` reports at least one uncorked capture stream open.
    MicRecording {
        recording: bool,
    },
}

/// A notice for one watcher ([`Event::Notice`]).
#[derive(Clone, Debug)]
pub enum Notice {
    /// Its input is delivered again, after the latch refused it.
    TakenAgain,
    /// Its keys went nowhere: `driver` drives (or nobody does, and it may
    /// not start driving now). Once per streak ([`State::nowhere`]).
    KeysGoNowhere { driver: Option<Who> },
    /// Keys it typed while the daemon reached the holder again, held until
    /// then, were refused as they were sent: the latch closed on them
    /// ([`Told::InputStopped`]'s notice), or only they were refused
    /// ([`Told::InputRefusedOnce`]'s).
    HeldRefused(Told),
    /// Keys it typed while the daemon reached the holder again, held until
    /// then, were dropped: it turned out not to answer (the terminal is
    /// unreachable), or the terminal ended. Told in these words, as input
    /// to an unreachable terminal is refused.
    HeldDropped(String),
}

/// An outcome the daemon tells as a value to a client of version 20 or
/// later, and in its words, as ever, to an older one: the
/// error a refused request or a notice carries.
#[derive(Debug, Clone)]
pub enum Told {
    /// "Not now" said by `by` still holds: ask again in `seconds`.
    NotNow { by: Who, seconds: u32 },
    /// The terminal at `address` takes no more input for now.
    InputStopped { address: String },
    /// One input to the terminal at `address` wasn't delivered.
    InputRefusedOnce { address: String },
}

impl std::fmt::Display for Told {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Told::NotNow { by, seconds } => write!(f, "{} said not now: ask again in {seconds} s", by.name),
            Told::InputStopped { address } => f.write_str(&yori_proto::input_stopped(address)),
            Told::InputRefusedOnce { address } => f.write_str(&yori_proto::input_refused_once(address)),
        }
    }
}

impl std::error::Error for Told {}

/// How a terminal's program ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Exited(Option<u32>),
    /// Its holder stopped without saying.
    Lost,
}

impl Ending {
    /// The event that says so.
    pub fn event(self) -> Event {
        match self {
            Ending::Exited(code) => Event::Exited { code },
            Ending::Lost => Event::Lost,
        }
    }
}

/// What a member who fell behind gets ([`Terminal::resync`]).
pub struct Resync {
    pub screen: Redraw,
    /// Who is here, who drives and the size, as of `screen`: the
    /// presences they missed were dropped with the rest.
    pub presence: Seen,
    pub approximate: bool,
    /// How the program ended, if it has: the event saying so may be among
    /// those missed.
    pub ended: Option<Ending>,
    /// Its program's own status, if it reports one.
    pub agent: Option<yori_proto::AgentStatus>,
    /// Its PTY line-discipline input mode.
    pub input_mode: yori_proto::InputMode,
    /// Whether `yori mic` currently reports an uncorked capture stream.
    pub mic_recording: bool,
    pub events: broadcast::Receiver<Event>,
}

/// What a member gets on joining (or when redrawn after falling behind).
pub struct Joining {
    /// Shared with everyone else sent the redraw of this screen state.
    pub screen: Bytes,
    /// The history asked for, of the same state (shared likewise).
    pub history: Option<PendingHistory>,
    pub size: (u16, u16),
    pub approximate: bool,
    pub unreachable: bool,
    /// How its program ended, if it already has: the event saying so went
    /// before `events` was subscribed, so the channel says it at once.
    pub ended: Option<Ending>,
    /// Its program's own status, if it reports one.
    pub agent: Option<yori_proto::AgentStatus>,
    /// Its PTY line-discipline input mode.
    pub input_mode: yori_proto::InputMode,
    /// Whether `yori mic` currently reports an uncorked capture stream.
    pub mic_recording: bool,
    pub events: broadcast::Receiver<Event>,
}
