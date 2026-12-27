//! One terminal (a program in a PTY, in a holder), its screen, and who is
//! watching or driving it. It belongs to one session for its whole life
//! ([`crate::session`]), but for one move: a session's Owner taking it out
//! of a shared session into a private session of their own
//! ([`Terminal::move_to_private`]). While it is in its session's listing it
//! tells the daemon's [`Events`] what it is after every change, under its own
//! lock (its title and folder at most once per [`TITLE_EVERY`]): its watchers
//! and driver among them, so every change of control is an event too.
//!
//! **Control is per terminal**, and **between people, not
//! windows** (D26). A member of the session
//! **watches** a terminal while they have it attached on a channel, and at
//! most one **person** drives it ([`Person`]: this machine's owners, all
//! their connections as one, or one member's key): every connection of
//! that person watching it types into it, and the terminal follows the
//! size of the one that last sent a key, or a resize while it looks at the
//! terminal (its **lead**). The first watcher who may drive a terminal
//! nobody drives drives it, by attaching or by its first key; closing the
//! last channel of the person who drives leaves nobody driving, and
//! nothing is held for anyone. Each terminal keeps its own watchers and
//! driver, so one person may drive several terminals and each follows its
//! own driver.
//!
//! **Asks**: a watcher who may drive asks the person
//! who drives; the ask ends handed, turned down ("Not now"), cancelled,
//! unanswered after its wait, or with the program, the asker, or nobody
//! driving any more, and both sides are told how.

mod agent_handover;
mod agents;
mod asks;
mod control;
mod create;
mod ending;
mod event;
mod input;
mod listing;
pub(crate) mod mic;
mod people;
mod ports;
mod program;
mod properties;
mod redraws;
mod seen;
mod watching;

use crate::events::Events;
use crate::grant::RecordedStarter;
use crate::holder::sweep::TokenHash;
use crate::link::Link;
pub use agents::{AgentTyping, Typed};
use anyhow::{Result, bail};
use asks::{Asked, NotNow};
pub use ending::{CannotEnd, Check, CheckedRefusal};
pub use event::{Ending, Event, Joining, Notice, Resync, Told};
use people::Watcher;
pub use people::{EndedBy, Keyed, Person, StartedBy, Who};
pub use redraws::PendingHistory;
use redraws::{Cached, CachedHistory};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;
use tokio::sync::broadcast;
pub use yori_vt::Screen;
use yori_vt::{MAX_COLS, MAX_ROWS, clipboard};

pub struct Terminal {
    /// Itself, for the timer that tells a coalesced title.
    me: Weak<Terminal>,
    /// Opaque: random, unique on this machine, the same for its whole life
    /// (across restarts too). Not its id in its holder ([`Terminal::holder_id`]).
    id: u64,
    /// The session it belongs to, and that session's name: for its whole
    /// life, but for a private move, which changes both
    /// under its state's lock ([`Terminal::move_to_private`]).
    seat: Mutex<Seat>,
    /// Its number in that session: never changes, never reused there.
    number: u32,
    /// The name it was given when it started, if any; it never changes.
    name: Option<String>,
    /// Who started it (an Editor may end only the terminals they started):
    /// a key, or this machine's own socket; nobody named for terminals
    /// from builds before M4; or nobody the daemon can know. Kept in the
    /// sessions file. Set again once its holder, unreachable when the
    /// daemon started, says the token its program carries.
    started_by: Mutex<RecordedStarter>,
    /// Who started it, as its listing names them: the name
    /// they were known by here, their key's fingerprint and their person.
    /// Set by the daemon before it is listed.
    starter: Mutex<Option<StartedBy>>,
    command: String,
    /// The holder the program runs in (a new connection to it, if the
    /// old one broke and the daemon reconnected), and its id there.
    link: Mutex<Arc<Link>>,
    holder_id: u64,
    events: broadcast::Sender<Event>,
    state: Mutex<State>,
    /// Fast-path gate for the current lead's keystrokes, kept outside `state`
    /// so lead typing never waits on `screen.feed()` or `redraw_within()`.
    /// Lock order when both are held: `state` -> `lead` -> `Link.inner`.
    lead: Mutex<LeadInput>,
    /// Called when what the sessions file keeps of it changes on its own
    /// (a kept terminal's folder): the daemon writes the file again.
    saver: Mutex<Option<Saver>>,
    /// Called immediately whenever an active microphone stream on this terminal
    /// is revoked (control move, role downgrade, detach, exit) so the helper
    /// flushes buffered audio with zero post-cutoff bleed.
    on_mic_revoked: Mutex<Option<MicRevoked>>,
}

/// Lead watcher state for lock-free-of-screen input delivery and agent quiet
/// tracking. Always synchronized from `State` under `state` -> `lead`.
#[derive(Default)]
struct LeadInput {
    /// Current lead `(connection_id, watcher)` while reachable and live.
    active: Option<(u64, Watcher)>,
    /// When a person's keys last reached its program: an agent's `Send` and
    /// `Keys` wait for [`yori_proto::QUIET`] after it.
    typed_at: Option<Instant>,
}

/// What a terminal calls when the sessions file should be written again.
pub type Saver = Arc<dyn Fn() + Send + Sync>;

/// What a terminal calls when an active microphone stream is revoked.
pub type MicRevoked = Arc<dyn Fn(u64) + Send + Sync>;

/// The session a terminal is in: its id and its name.
#[derive(Clone, Debug)]
struct Seat {
    session: u64,
    name: String,
}

struct State {
    /// Output is applied and broadcast under this lock, so a redraw plus a
    /// subscription taken together never miss or repeat bytes.
    screen: Screen,
    /// The output offset just after the last byte applied to `screen`.
    applied: u64,
    /// Why the screen is approximate (rebuilt from buffered output, or
    /// output was missed), if it is.
    approximate: Option<String>,
    /// Its holder isn't answering (see [`Event::Unreachable`]).
    unreachable: bool,
    /// The members watching it: those with it attached on a channel, by
    /// connection id, each with their window size here.
    watchers: BTreeMap<u64, Watcher>,
    /// The **lead**: the connection of the person who drives it whose size
    /// it follows, if anyone drives it (D26). Every other connection of
    /// that person watching it drives it too ([`State::drives`]).
    driver: Option<u64>,
    /// Its session's members as the session last said ([`Terminal::set_roster`]):
    /// `Presence` lists them all, watching or not.
    roster: BTreeMap<u64, Who>,
    /// Resizes applied to `screen` (tried, even if they failed): with
    /// `applied` and the size, which state of the screen a redraw is of.
    resizes: u64,
    /// The screen took a size while the daemon reached its holder again,
    /// which its PTY couldn't be told: told once it is reached
    /// ([`Terminal::carry_on`]).
    size_owed: bool,
    /// The redraw of the screen's current state, built the first time a
    /// joiner or a member who fell behind needed it and shared by everyone
    /// who needs it at that state. Dropped
    /// on any change to the screen (output, which is also how modes change,
    /// or a resize).
    redraw: Option<Cached>,
    /// How many redraws were built: for tests, which prove one is shared.
    redraws_built: u64,
    /// The histories of the screen's current state, one
    /// for each of [`HISTORY_SIZES`] asked: built the first time a joiner
    /// asked for as many, shared by everyone who asks for as many at that
    /// state, dropped with the redraw.
    histories: Vec<CachedHistory>,
    /// How many histories were built: for tests, as `redraws_built`.
    histories_built: Arc<std::sync::atomic::AtomicU64>,
    /// Takes clipboard reads out of the output members are sent, and
    /// what it holds back out of redraws.
    clipboard: clipboard::Reads,
    /// How the program ended, once it has: kept as well as sent, so a
    /// member who falls behind just then is still told ([`Terminal::resync`]).
    ended: Option<Ending>,
    /// Who ended its program, and the holder link their end was sent on
    /// ([`ending`]): the first person's end, kept once it exited.
    end_sent: Option<ending::EndSent>,
    /// Where it tells what it is now: from when it is put in its session
    /// until it leaves it.
    log: Option<Arc<Events>>,
    /// Where control moving on it is recorded: its
    /// session's history, for as long as `log`.
    history: Option<Arc<crate::history::History>>,
    /// The title and folder its listing says, changed at most once per
    /// [`TITLE_EVERY`] (the latest, once that has passed).
    title: Option<String>,
    folder: Option<String>,
    /// The folder its foreground process is in, as its holder last read it: its
    /// folder while the program reports none (OSC 7). The holder reads it with
    /// its program.
    folder_read: Option<String>,
    /// The folder it was started in, if the daemon knows it: its folder
    /// until the program reports one, or its holder reads one.
    started_in: Option<String>,
    /// When the listing's title or folder last changed.
    titled_at: Option<Instant>,
    /// A later change is waiting for [`TITLE_EVERY`] to pass, on this
    /// timer (stopped with the terminal).
    title_due: bool,
    title_timer: Option<crate::TaskGuard>,
    /// The seq its listing was at once it said how the program ended: a
    /// subscribed connection is sent `Exited` only once it has been sent
    /// that far.
    ended_at: Option<u64>,
    /// A process in it failed to start at its process cap (its holder says).
    cap_hit: bool,
    /// Its foreground program, as its holder last said:
    /// listed while the program runs. The holder reads it at most once a
    /// second and says only when it changes.
    program: Option<yori_proto::Program>,
    /// Kept: if its program is gone without ending by
    /// itself, it returns as a shell or resumed chat.
    keep: bool,
    /// Its program's status reports and turns.
    agent: crate::agent::Records,
    /// The program's own record as its listing says it,
    /// changed at most once per [`TITLE_EVERY`] with its title.
    listed_agent: Option<yori_proto::AgentInfo>,
    /// Its program's pid, the leader of its Unix session, if the daemon
    /// knows it: whose foreground says which program wrote a report.
    program_pid: Option<u32>,
    /// The hash of the token its program carries, as the sessions file
    /// keeps it, if the daemon knows it.
    token_hash: Option<TokenHash>,
    /// Output before this offset was written before this daemon took the
    /// terminal over (its holder replays it): a status query in it was
    /// asked of another daemon, or of none, and isn't answered now, so no
    /// late answer lands in the program's input as if typed.
    answers_from: u64,
    /// Its program ended while no daemon ran: its holder is sending its
    /// last output, then the exit. It isn't running meanwhile.
    exiting: bool,
    /// When it exited among the machine's exited terminals, once its
    /// session has it as exited ([`Terminal::set_exit_order`]): the first
    /// to exit is the first to leave a full session's list.
    exit_order: Option<u64>,
    /// The asks of the person who drives it, in the order
    /// they were made: at most [`yori_proto::MAX_ASKS`], one per person.
    /// Each is put to every new driver (the asker told it moved) until it
    /// is handed control, turned down, cancelled, unanswered for its wait,
    /// or ends (the program ended, the asker left or may no longer drive,
    /// or nobody drives any more).
    asks: Vec<Asked>,
    /// Who was turned down lately: their next ask is
    /// refused until then. Pruned as asks come; one entry per person.
    not_now: Vec<NotNow>,
    /// The timer that ends asks unanswered, while any wait.
    ask_timer: Option<crate::TaskGuard>,
    /// The watchers whose clients say they look at it now (`Looking`): a
    /// report, deciding no permission, told only to its watchers and never to
    /// the events. Only ever watchers: each leaves with its channel. A resize
    /// from one of the driving person's connections that looks at it makes that
    /// one the lead (D26).
    looking: std::collections::BTreeSet<u64>,
    /// Who drove before the person who drives it now: whom `HandBack` gives it
    /// to. One person, kept by the daemon, set whenever someone starts driving,
    /// gone when nobody does.
    drove_before: Option<Person>,
    /// The watchers told their keys go nowhere since control last moved: one
    /// notice per streak of dropped keys. Each leaves with its channel, or once
    /// its keys reach the program.
    nowhere: std::collections::BTreeSet<u64>,
    /// The highest of its agent's turns each person has **seen**, as their
    /// clients said (`Seen`): never lowered, never past the turns counted. One
    /// entry per person (D26); told to each person's subscriptions only
    /// ([`TerminalFacts::seen`]), as far as its listing says
    /// ([`State::seen_told`]). Kept in its record in `terminals.state`, so a
    /// restart or a crash keeps it.
    seen: BTreeMap<Person, u64>,
    /// The terminal it is a helper of, by id, and whether
    /// it outlives that one's program. Set once, before it is listed.
    parent: Option<u64>,
    outlive: bool,
    /// The agent's conversation its program runs, as
    /// it was started with one: set once, before it is listed, and kept in
    /// its record in `terminals.state`. Listed, and counted as running,
    /// only while its program runs ([`Terminal::conversation`]).
    conversation: Option<yori_proto::Conversation>,
    /// The TCP ports its processes listen on, as last looked up: told
    /// to the machine's Owners only ([`TerminalFacts::ports`]). None once
    /// its program has ended.
    ports: Vec<yori_proto::Port>,
    /// What keeps `ports` current while its program runs: woken by its
    /// output, stopped as its program ends.
    ports_watch: Option<crate::ports::Watch>,
    /// The terminal's current PTY line-discipline input mode (`termios`
    /// `ICANON` and `ECHO`), as last reported by its holder.
    input_mode: yori_proto::InputMode,
    /// Spawned with Yori's virtual microphone environment (`PULSE_SERVER` /
    /// `ALSA_CONFIG_PATH`).
    mic_ready: bool,
    /// Incremented whenever the terminal's driver changes or a member's role
    /// drops, so late mic datagrams from a prior control generation are dropped.
    control_generation: u64,
    /// Which connection currently holds the live microphone stream on this terminal.
    mic_holder: Option<u64>,
    /// Whether `yori mic` reports at least one uncorked capture stream open.
    mic_recording: bool,
}

/// The size a terminal takes when a client asks for `cols` × `rows`: held
/// at the ceiling (`yori_vt::MAX_COLS` × `MAX_ROWS`) in each direction that
/// asks for more, and `Presence` says the size it really is, which the
/// client fits. Only a zero size is an error.
pub fn held_size(cols: u16, rows: u16) -> Result<(u16, u16)> {
    if cols == 0 || rows == 0 {
        bail!("a terminal needs at least one column and one row (asked for {cols}x{rows})");
    }
    Ok((cols.min(MAX_COLS), rows.min(MAX_ROWS)))
}

/// What members are told about an **unreachable** terminal (see
/// [`Event::Unreachable`]), when it becomes so and when they join it.
pub fn unreachable_why(name: &str) -> String {
    format!(
        "{name} is unreachable: its holder isn't answering. The program may still be running; \
         the daemon keeps trying to reach it"
    )
}

/// Why a terminal can't be ended in the moment its holder's connection is
/// being made again (it broke, or a restart in place failed), before the
/// daemon has reached the holder or found it unreachable.
const REACHING_AGAIN: &str = "the daemon is connecting to its holder again; nothing was sent, so try again in a moment";

/// A new screen, its size clamped to the limits (for sizes a holder
/// reports, which are untrusted).
pub fn new_screen(cols: u16, rows: u16) -> Result<Screen> {
    Screen::new(cols.clamp(1, MAX_COLS), rows.clamp(1, MAX_ROWS))
}

/// Where a terminal's program runs: terminal `id` of the holder `link`
/// reaches.
pub struct InHolder {
    pub link: Arc<Link>,
    pub id: u64,
}

/// The screen a terminal starts with: it reflects its program's output up
/// to `applied`, and `approximate` says why it is approximate, if it is.
pub struct FirstScreen {
    pub screen: Screen,
    pub applied: u64,
    pub approximate: Option<String>,
}

impl FirstScreen {
    /// `screen`, nothing applied to it yet: exact.
    pub fn fresh(screen: Screen) -> FirstScreen {
        FirstScreen { screen, applied: 0, approximate: None }
    }
}

/// How a terminal kept as exited ended: its program's exit code, if it
/// had one, and its place among its session's exited terminals.
pub struct Exited {
    pub code: Option<u32>,
    pub order: u64,
}

/// Where a terminal belongs: its own id, its session (id and name), its
/// number there and its own name, if any. None of it ever changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub session: u64,
    pub session_name: String,
    pub id: u64,
    pub number: u32,
    pub name: Option<String>,
}

impl Place {
    /// The address the terminal here has: `session/name`, or
    /// `session/number` for one with no name.
    pub(crate) fn address(&self) -> String {
        let terminal = self.name.clone().unwrap_or_else(|| self.number.to_string());
        format!("{}/{terminal}", self.session_name)
    }
}

impl std::fmt::Debug for Terminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Terminal").field("address", &self.address()).field("id", &self.id).finish()
    }
}

#[cfg(test)]
mod tests;
