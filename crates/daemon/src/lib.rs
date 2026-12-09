//! The yori daemon: one per machine. It keeps terminals running while
//! nobody is attached and lets several people share them.
//!
//! Terminals belong to **sessions** ([`session`]): named sets of terminals
//! with their members. A connection that subscribes is sent a snapshot of
//! the sessions it may see and then every change to them, in order
//! ([`events`]). Each terminal keeps its screen (a `yori_vt` screen
//! fed by the program's output), so someone joining late gets the current
//! screen at once instead of a replay. Exactly one member drives each
//! terminal (their keystrokes reach the program, and the terminal takes
//! their window size); everyone else watches. What a connection may do
//! comes from its [`Grant`], which the transport that accepted it hands to
//! [`Daemon::serve`] (Owner of the machine, or a role in some sessions),
//! never from what the client claims; the daemon decides every request by
//! it. Who it is ([`Peer`]: this machine's own socket, or a device key)
//! comes from the transport too: a network connection's grant is what this
//! machine's trust store gives its key ([`Daemon::admit`]), and a change to
//! the store reaches it at once.
//!
//! **Identity** ([`identity`]): each home has a device key, made on the
//! daemon's first start, a name, and a trust store of who may connect
//! (`yori_net` owns their formats); the daemon is their only writer, and
//! reads its settings (`config.toml`, [`settings`]) when it starts.
//!
//! Programs don't run in the daemon: they run in **holders** ([`holder`]),
//! one per daemon version, so the daemon can restart (or crash) without
//! ending them. On start the daemon adopts every holder in
//! `YORI_HOME/holders/` and restores screens: exactly, from the screens a
//! daemon saved when it handed over ([`state`]), or approximately, from
//! the output the holder kept. It never kills a holder it can't speak to.
//! A holder that still listens but isn't answering keeps its terminals
//! listed as **unreachable** (and their saved screens kept) while the
//! daemon keeps trying to reach it, backing off; only a holder whose socket
//! no longer accepts has died, and its terminals are **lost**, and the
//! daemon ends whatever their programs had started (their tokens are kept
//! in `state/terminals.state`; see [`holder::sweep`]).
//!
//! Nothing Yori runs can take the machine down ([`platform::limits`]):
//! each terminal's processes are capped, and with a systemd user manager
//! every holder runs in a scope of its own in one slice whose memory is
//! capped as a whole.

mod access;
mod adding_machines;
mod adopt;
mod adopt_on_start;
pub mod agent;
mod agent_seen;
mod attach;
mod bring_back;
mod catch_up;
mod channel_closing;
mod chat_relay;
mod config;
mod conn;
mod connection;
mod conversation;
mod credit;
mod ended;
pub mod events;
mod files;
mod forward;
#[cfg(test)]
mod golden;
mod grant;
mod grant_checks;
mod handover;
mod hang_up;
pub mod history;
pub mod holder;
mod home_relay;
pub mod identity;
mod invites;
mod key_changing;
mod launch;
mod link;
pub mod lock;
mod log;
mod major_one;
pub mod network;
mod opening;
mod orchestrate;
pub mod pairing;
mod peer_relay;
pub mod platform;
mod private;
mod reaching;
mod records;
mod relay_asks;
pub mod release_check;
mod request;
mod serve;
mod served;
pub mod session;
mod sessions_saved;
pub mod settings;
mod start_terminal;
mod startup;
pub mod state;
mod state_writes;
mod status;
pub mod structure;
mod task_guard;
mod terminal;
pub mod test_hooks;
mod transfer;
pub mod update;
pub mod version;
mod worktrees;

pub(crate) use adopt_on_start::Unanswered;
pub use chat_relay::{CHAT_BOUNDS_VAR, ChatBounds};
pub(crate) use config::ANY_PORT_NOTE;
pub use config::{ANY_PORT_VAR, Config, Launch, Limits, PUT_BASE_VAR, PairUnfinished, Places, TEST_STARTED_VAR};
pub(crate) use conn::{Channel, Conn, Lane, TrustedConn};
pub(crate) use credit::Credit;
use events::Events;
pub use grant::{Admission, Grant, Peer, SessionGrants, Starter};
pub(crate) use grant_checks::{check_command, check_folder};
pub(crate) use handover::InPlace;
pub use handover::in_place_wait;
use identity::Identity;
use key_changing::ChangingKeys;
use link::Link;
pub use link::{MAX_HOLDER_INPUT, MAX_WAITING_INPUT};
pub use log::Log;
use log::log;
use session::Sessions;
pub(crate) use sessions_saved::StartedAs;
pub use startup::bytes;
use state::{TerminalEntry, TerminalRecord};
use state_writes::Writes;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
pub(crate) use task_guard::TaskGuard;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use yori_proto::{self as proto, EndedTerminal};

/// How long a connection the daemon closes, or takes a session from, has
/// to take what it is sent first: one that doesn't by then
/// is closed without it, so nothing more reaches it either way. 2 s
/// ([`proto::timers`]).
pub(crate) fn flush_wait() -> Duration {
    proto::timers::get().flush_wait
}

/// The most terminals a member (a grant of some sessions) may run that
/// they started, in one session.
pub const MEMBER_TERMINALS: usize = 16;

/// How long a network connection has to say hello once its transport has
/// let it in: 10 s ([`proto::timers`]).
pub(crate) fn hello_wait() -> Duration {
    proto::timers::get().hello_wait
}

/// One machine's daemon: its sessions and their terminals, the holders the
/// programs run in, and the connections of the people using them.
pub struct Daemon {
    me: Weak<Daemon>,
    config: Config,
    /// Taken before any terminal's own lock, never after one.
    sessions: Mutex<Sessions>,
    /// Every change to the sessions, for subscribers. Its lock is taken
    /// last, after the sessions' and any terminal's.
    events: Arc<Events>,
    /// Each session's history. Its lock is taken after the
    /// sessions' and any terminal's, and before the events'.
    history: Arc<history::History>,
    /// This machine's key, name, trust store and settings.
    identity: Arc<Identity>,
    /// The connections the trust store let in, by member id: a change to
    /// the store reaches each at once.
    trusted: Mutex<BTreeMap<u64, TrustedConn>>,
    /// The member ids of the connections open now: each new one is random
    /// (so it counts nothing) and none of these.
    member_ids: Mutex<BTreeSet<u64>>,
    /// The keys whose trust is being changed now: no connection with one
    /// starts driving by itself meanwhile ([`Daemon::changing_key`]).
    changing_keys: ChangingKeys,
    /// One change to the trust store at a time, written down and applied
    /// to every connection it reaches before the next.
    changing_trust: tokio::sync::Mutex<()>,
    /// Bumped at every change to the trust store or the key: whether and
    /// where to listen on the network is decided again.
    trust_changed: watch::Sender<u64>,
    /// The last of those the network has been made to match.
    listened_as_of: watch::Sender<u64>,
    /// Whether, and where, it listens on the network now.
    listening: Mutex<network::Listening>,
    /// The pairing window, if one is open, and the pairing limits' counts.
    /// Never held across an `.await`.
    pairings: Mutex<pairing::Pairings>,
    /// The invites waited on, the joins in progress, and the limits on
    /// guessing key codes.
    invites: invites::Invites,
    /// Joins refused, logged once a minute per kind.
    join_refusals: yori_net::quic::Said,
    /// Members' starts in progress, by the place each holds: its session
    /// and who starts it. Taken after the sessions' lock.
    member_starts: Mutex<BTreeMap<u64, (u64, Starter)>>,
    /// Conversations' starts in progress. Taken after the
    /// sessions' lock.
    conversation_starts: conversation::Starts,
    /// Holders this daemon speaks to, in the order it found or started them.
    holders: Mutex<Vec<Arc<Link>>>,
    /// Holders that listen but aren't answering, by socket: their
    /// terminals are unreachable while the daemon keeps trying them.
    unanswered: Mutex<BTreeMap<PathBuf, Unanswered>>,
    /// The task trying each ([`Daemon::reach`]), by socket: one per holder.
    reaching: Mutex<BTreeMap<PathBuf, TaskGuard>>,
    /// Held while a holder that answered again is adopted, while the
    /// screens of unreachable terminals are written, and while handing
    /// over, so none of these overlap.
    adopting: tokio::sync::Mutex<()>,
    /// The chats this machine relays, one for each session that has one.
    chat_relays: Arc<chat_relay::ChatRelays>,
    /// Puts every chat in order, hourly.
    chat_tending: Mutex<Option<TaskGuard>>,
    /// The repositories found under the home, and the search that finds
    /// them.
    repositories: Arc<worktrees::Repositories>,
    /// The order of this daemon's lists of worktrees and its removals.
    worktree_generations: Arc<worktrees::Generations>,
    /// The size on disk of each linked worktree, and the measuring of
    /// those not known yet.
    worktree_sizes: Arc<worktrees::Sizes>,
    /// `restart.state` is a newer build's: never written over.
    state_too_new: AtomicBool,
    lost: Mutex<Vec<String>>,
    /// Terminals whose program ended while no daemon was running.
    ended: Mutex<Vec<EndedTerminal>>,
    /// The running terminals' records (their tokens), by holder instance
    /// and terminal id, kept in `state/terminals.state`.
    records: Mutex<BTreeMap<(u64, u64), TerminalRecord>>,
    /// One write of `terminals.state` at a time, each of the newest records.
    writing_records: Mutex<()>,
    /// What each person has seen changed since the records were last
    /// written for it (`Daemon::save_seen`), and whether a writer for it is
    /// queued or writing: many raises at once are one write.
    seen_owed: AtomicBool,
    seen_writing: AtomicBool,
    /// `terminals.state` is a newer build's, or a damaged one that couldn't
    /// be moved aside: never written over.
    records_left_alone: AtomicBool,
    /// This daemon handed over and wrote `terminals.state` for the last
    /// time: the next daemon owns it, so nothing more is written to it.
    records_sealed: AtomicBool,
    /// The sessions `state/sessions.state` kept when this daemon started
    /// (with where each came in it): adopted terminals go back in them.
    kept_sessions: Mutex<BTreeMap<u64, (u64, String)>>,
    /// The terminals it kept, by id, with their session's: each adopted
    /// one takes its keep flag and folder from here, and once every holder
    /// has been tried the exited ones are listed again and the kept ones
    /// whose program is gone come back ([`Daemon::bring_back`]).
    kept_terminals: Mutex<BTreeMap<u64, (u64, TerminalEntry)>>,
    /// One write of `sessions.state` at a time, each of the newest sessions.
    writing_sessions: Mutex<()>,
    /// A write of `sessions.state` is on its way and will write the newest:
    /// another change meanwhile needs no write of its own.
    sessions_due: AtomicBool,
    /// This daemon handed over and wrote `sessions.state` for the last
    /// time: the next daemon owns it, so nothing more is written to it.
    sessions_sealed: AtomicBool,
    /// `sessions.state` is a newer build's, or a damaged one that couldn't
    /// be moved aside: never written over.
    sessions_left_alone: AtomicBool,
    /// `sessions.state` couldn't be read when this daemon started (a newer
    /// build's, or damaged and moved aside): which exited terminals its
    /// screens in `state/screens/` belong to isn't known, so none is pruned.
    sessions_unread: AtomicBool,
    /// One write of `structure.state` at a time, each of the newest
    /// structure.
    writing_structure: Mutex<()>,
    /// A write of `structure.state` is on its way and will write the newest.
    structure_due: AtomicBool,
    /// This daemon handed over and wrote `structure.state` for the last
    /// time: the next daemon owns it.
    structure_sealed: AtomicBool,
    /// `structure.state` is a newer build's, or a damaged one that
    /// couldn't be moved aside: never written over, and every edit refused.
    structure_left_alone: AtomicBool,
    /// In-process holders (tests and in-process machines). Owned here but
    /// never stopped by the daemon: like holder processes, they outlive it
    /// on purpose, and each ends once its last terminal is forgotten.
    in_process_holders: Mutex<Vec<JoinHandle<()>>>,
    /// One holder start at a time, so two new terminals don't start two.
    launching: tokio::sync::Mutex<()>,
    /// Waits for the holders this daemon started (it is their parent).
    reapers: Mutex<Vec<TaskGuard>>,
    handing_over: AtomicBool,
    /// Set once the connection that asked for a handover has closed: the
    /// daemon's work is done and it should exit (or, in place, exec
    /// [`Daemon::in_place`]).
    handed_over: watch::Sender<bool>,
    /// A handover in place: the successor's copy to exec, and its build.
    in_place: Mutex<Option<InPlace>>,
    /// The last handover in place's round (one more for each), kept with it
    /// in `in_place`: an earlier one's asker or wait never moves a later
    /// one along.
    in_place_round: AtomicU64,
    /// Held while builds' copies are pruned, and while a restart in place
    /// names the build it copies: pruning never removes that one.
    pruning: Mutex<()>,
    /// The holders a handover in place let go of, to reach again if the
    /// exec fails.
    released: Mutex<Vec<Arc<Link>>>,
    /// Whether [`Daemon::serve_unix`] takes connections: not from a
    /// handover in place on (they wait in the socket's backlog for the
    /// next image, or for this one if its exec fails).
    accepting: watch::Sender<bool>,
    /// Setting the slice's memory guard when the daemon started: why it
    /// failed, if it did (what is in force is read when asked).
    memory_set: Mutex<std::result::Result<(), String>>,
    /// Notes for [`Daemon::limits_said`].
    said: Mutex<Vec<String>>,
    /// Where a test stops it ([`test_hooks`]).
    stops: test_hooks::Stops,
    /// The newest signed release it knows of, told to every Owner of the
    /// machine ([`release_check`]).
    latest_release: release_check::Latest,
    /// Counts each change of the endpoints bound, whose views of the
    /// networks say whether direct paths are on.
    networks_bound: watch::Sender<u64>,
    /// The state files' writes in progress ([`Daemon::stop_writing`]).
    writes: Writes,
    /// The grants of keys a transport in this process chose, not the trust
    /// store ([`Admission::keyed`]: the scenario harness's people, tests),
    /// by key: what a call from inside a terminal one of them started acts
    /// with. Empty in every shipped daemon, whose keys are
    /// all the trust store's.
    keyed: Mutex<BTreeMap<[u8; 32], Grant>>,
    /// One helper started at a time, counted against its bounds and listed
    /// before the next is counted.
    helpers_starting: tokio::sync::Mutex<()>,
    /// The tokens of terminals whose program has ended, the newest
    /// [`MAX_ENDED_TOKENS`], each with its terminal's id ([`Daemon::ended_token`]).
    ended_tokens: Mutex<std::collections::VecDeque<(String, u64, Option<Starter>)>>,
    /// Every connection being served, by its id: a private move closes
    /// other members' channels on the terminal it moves.
    /// Taken out before its connection's writer is let finish.
    conns: Mutex<BTreeMap<u64, Conn>>,
    /// One private move at a time: each is written down
    /// and applied before the next is looked at.
    moving: tokio::sync::Mutex<()>,
}
