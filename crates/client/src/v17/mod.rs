//! The client on protocol version 16 (the structure and foreground
//! programs, history before attaching; the client each connection is, and
//! what a machine said when it refused this home's key; the news that the
//! machines this home dials changed, and the SSH address this home opens
//! each machine's folders in an editor over; who looks at each terminal
//! now). Everything that knows the protocol is in here, behind the crate's
//! own types.
//!
//! - **One connection** to the daemon, said hello on once ([`Link`]).
//!   Channel 0 carries the requests, matched to their answers by id, and
//!   the subscription's events; each attached terminal has a channel of
//!   its own ([`attachment`]), with its own credit.
//! - **The list is the subscription's**: a snapshot, then every change as
//!   an event, applied in order to the daemon's own listing
//!   ([`Change::apply`]). Nothing is polled. A connection that ends is
//!   replaced by the next one ([`Core::supervise`]), which resumes after
//!   the last event applied, or takes a fresh snapshot when the daemon
//!   says it missed them (another epoch, or too long away).
//! - **The reader never waits**: what it reads for a terminal's channel
//!   goes to that attachment's own task, so a pane that can't keep up
//!   holds up nobody else; its credit stops the daemon instead.

pub(crate) mod attachment;
pub(crate) mod blind;
pub(crate) mod chat;
mod chat_wire;
mod closing;
mod connect;
pub(crate) mod direct_paths;
mod doubt;
pub(crate) mod exec;
#[cfg(test)]
mod fake;
pub(crate) mod files;
mod hearing;
pub(crate) mod history;
pub(crate) mod home_relay;
pub(crate) mod home_socket;
mod joined;
pub(crate) mod link;
mod listing;
pub(crate) mod machines;
pub(crate) mod nearby;
mod orchestrate;
mod owner_news;
mod path;
mod reader;
pub(crate) mod release;
pub(crate) mod sessions;
pub(crate) mod sharing;
pub(crate) mod structure;
mod supervise;
mod telling;
mod terminals;
#[cfg(any(test, feature = "test-hooks"))]
mod test_hooks;
mod this_machine;
pub(crate) mod worktrees;

use crate::daemon::Daemon;
use crate::{Error, Feature, Options, Role, Session};
use doubt::Doubts;
use link::Link;
use listing::Listing;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use telling::Tell;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, watch};
use yori_proto::{self as proto, ClientMsg, ServerMsg};

/// What a connection's transport gives it, which the daemon decides by
/// (D18): only the transport knows, never a message.
#[derive(Debug, Clone, Copy)]
struct Transport {
    /// The grant is Owner of the machine, so every session is seen.
    owns_machine: bool,
}

/// This machine's Unix socket: Owner of the machine (protocol.md, Grants).
/// Another machine's connection says the same when this home is one of
/// its devices, as this home's own trust store records what that machine
/// gives it: never from `Welcome`.
const LOCAL: Transport = Transport { owns_machine: true };

/// What a connection reads from and writes to: this machine's socket, or
/// another machine's QUIC stream.
type Rd = Box<dyn AsyncRead + Unpin + Send>;
type Wr = Box<dyn AsyncWrite + Unpin + Send>;

/// A connection's two halves: what it reads from and what it writes to.
type Halves = (Rd, Wr);

/// How this client reaches its daemon.
enum Way {
    /// This machine's, through its socket.
    Local,
    /// Another machine's, over QUIC: dialed with this
    /// home's key, at the addresses this home keeps for it, by its key.
    Remote(Box<Remote>),
}

/// Another machine, as this home dials it.
struct Remote {
    /// Its name here, as messages name it.
    name: String,
    /// The key it must prove, whichever way it answers.
    key: yori_net::PublicKey,
    /// Where it is dialed, and its home relay, as this home lists it: read
    /// again before every dial after the first ([`Core::list_again`]).
    listed: Mutex<home_socket::Listed>,
    dialer: yori_net::quic::Dialer,
    transport: Transport,
    /// Waited for before each dial, when given ([`crate::Options::dialing`]).
    dialing: Option<Arc<tokio::sync::Semaphore>>,
}

impl Remote {
    /// `machine`, as this home's daemon lists it, dialed with the home's
    /// `key`, waiting for `dialing` before each dial when given, saying
    /// and hearing what `dials` gives.
    fn of(
        machine: &proto::MachineInfo,
        key: yori_net::DeviceKey,
        dialing: Option<Arc<tokio::sync::Semaphore>>,
        dials: &crate::Dials,
    ) -> Result<Remote, Error> {
        let listed = home_socket::Listed::of(machine)?;
        Ok(Remote {
            name: listed.reach.name.clone(),
            key: listed.reach.key,
            listed: Mutex::new(listed),
            dialer: dials.dialer(key, yori_net::quic::Timers::default()),
            transport: Transport { owns_machine: matches!(machine.gives, proto::Gives::Owner) },
            dialing,
        })
    }
}

/// The protocol version this module speaks: this build's, every field and
/// message of it handled here (a version is numbered when it merges, so
/// it is written in one place, `yori_proto`'s).
const VERSION: u32 = proto::PROTOCOL_VERSION;

/// How many history entries wait for a slow reader of
/// [`crate::Client::history_news`] before it is told to read again.
const HISTORY_NEWS: usize = 256;

/// What every task of one client shares.
pub(crate) struct Core {
    daemon: Daemon,
    /// What its dials of other machines say and hear ([`Options::dials`]).
    dials_with: crate::Dials,
    /// Start this machine's daemon again once none comes back after a
    /// connection ended ([`Options::start_again`]).
    start_again: bool,
    way: Way,
    /// The name this client says hello with.
    name: String,
    /// The protocol version it says hello in: this build's, until a daemon
    /// refuses it saying it speaks another, which it is then said hello to
    /// in (no version keeps a client from
    /// a daemon; a message one of them can't read fails alone).
    speak: std::sync::atomic::AtomicU32,
    /// The connection now, while there is one.
    link: watch::Sender<Option<Arc<Link>>>,
    /// Why there is none, for requests made meanwhile.
    why: Mutex<Error>,
    /// What the last daemon offered.
    capabilities: Mutex<Vec<String>>,
    listing: Mutex<Option<Listing>>,
    sessions: watch::Sender<Vec<Session>>,
    /// The machine's pins, as the app's types: `None` when it doesn't send
    /// them (this home isn't an Owner there) or before the first snapshot.
    pins: watch::Sender<Option<crate::Pins>>,
    /// The machines this home dials, as its daemon last answered
    /// `Machines`: `None` before that. Read again by
    /// [`machines::keep_machines`], once something asks for them, whenever the
    /// daemon says they changed and after every fresh snapshot.
    machines: watch::Sender<Option<Vec<crate::Machine>>>,
    /// Wakes [`machines::keep_machines`] to read them again.
    reread: Arc<tokio::sync::Notify>,
    /// Counts the times its daemon said who has access changed, or may have
    /// while this client wasn't told (a fresh snapshot, or a resume):
    /// [`crate::Client::access_changes`].
    access: watch::Sender<u64>,
    /// The latest release its daemon told last ([`release`]).
    news: owner_news::OwnerNews,
    /// Each session history's new entries, as its daemon tells them, and a
    /// fresh snapshot (entries may have been missed):
    /// [`crate::Client::history_news`].
    history: tokio::sync::broadcast::Sender<crate::HistoryNews>,
    /// [`machines::keep_machines`] has been started.
    reading: std::sync::atomic::AtomicBool,
    /// Closed for good ([`Core::close_now`]): never reached again, and
    /// every request is answered `Closed`.
    closed: std::sync::atomic::AtomicBool,
    /// The close sent to another machine then, until it has gone out.
    closing: Mutex<Option<yori_net::quic::Closer>>,
    next_id: AtomicU64,
    /// Tests only ([`crate::Client::hold_disconnected`]): stay away.
    held: watch::Sender<bool>,
    /// How the machine is doing.
    state: watch::Sender<crate::MachineState>,
    /// Bumped each time the machine stops answering: keys typed blind are
    /// counted from then ([`blind::Blind`]).
    quiet: Arc<AtomicU64>,
    /// When the machine was last heard on a connection.
    seen: Mutex<Option<std::time::SystemTime>>,
    /// What this client tells this home's daemon of the machine it dials
    /// (`MachineReached`), sent in the order told, one at a time, by
    /// [`telling`]'s `tell_in_order` (started with the first): so a reach told before
    /// a refusal never lands after it and undoes it.
    telling: Mutex<Option<mpsc::UnboundedSender<Tell>>>,
    /// This home's daemon keeps when another machine was last reached
    /// (`"machine-seen"`), as its last answer to [`Core::tell_home`] said:
    /// until one says it doesn't, a client says so as a connection ends
    /// and once a minute while it answers, as well as when it reaches it.
    home_keeps_seen: std::sync::atomic::AtomicBool,
    /// The connection that ended last and when, until it is asked why:
    /// another machine that stopped trusting this home closes it saying
    /// so, and one whose daemon restarts says that.
    ended: Mutex<Option<(Arc<Link>, tokio::time::Instant)>>,
    /// How each doubt of a connection ended, counted ([`Doubts`]).
    doubts: Doubts,
    /// How many times this client got in at another machine, and how
    /// many times it said that machine was offline: counted, for tests.
    got_in: AtomicU64,
    said_offline: AtomicU64,
    /// The last dial got no connection because nothing takes one there
    /// now ([`connect`]'s `none_taken`): what a restart looks like from outside,
    /// which [`Core::supervise`] asks after a daemon said it was
    /// restarting.
    none_taken: std::sync::atomic::AtomicBool,
    /// How many times the transport was asked to dial the machine:
    /// counted, for tests.
    dials: AtomicU64,
    /// Tests only ([`Core::lose_close_reasons`]): every closing packet's
    /// reason is taken as lost, as one the network dropped.
    #[cfg(feature = "test-hooks")]
    loses_close_reasons: std::sync::atomic::AtomicBool,
}

impl Core {
    /// A client of the daemon `options` say, reached `way`, not yet
    /// connected: [`Core::connect`], [`Core::connect_remote`].
    fn new(options: Options, way: Way) -> Core {
        let state = match way {
            Way::Local => crate::MachineState::Local,
            Way::Remote(_) => crate::MachineState::Connecting,
        };
        Core {
            daemon: Daemon::new(options.home, options.yori, options.env),
            dials_with: options.dials,
            start_again: options.start_again,
            way,
            name: options.name.unwrap_or_else(default_name),
            speak: std::sync::atomic::AtomicU32::new(VERSION),
            link: watch::channel(None).0,
            why: Mutex::new(Error::Disconnected),
            capabilities: Mutex::new(Vec::new()),
            listing: Mutex::new(None),
            sessions: watch::channel(Vec::new()).0,
            pins: watch::channel(None).0,
            machines: watch::channel(None).0,
            access: watch::channel(0).0,
            news: owner_news::OwnerNews::default(),
            history: tokio::sync::broadcast::channel(HISTORY_NEWS).0,
            reread: Arc::new(tokio::sync::Notify::new()),
            reading: std::sync::atomic::AtomicBool::new(false),
            closed: std::sync::atomic::AtomicBool::new(false),
            closing: Mutex::new(None),
            next_id: AtomicU64::new(1),
            held: watch::channel(false).0,
            state: watch::channel(state).0,
            quiet: Arc::new(AtomicU64::new(0)),
            seen: Mutex::new(None),
            telling: Mutex::new(None),
            home_keeps_seen: std::sync::atomic::AtomicBool::new(true),
            ended: Mutex::new(None),
            doubts: Doubts::default(),
            got_in: AtomicU64::new(0),
            said_offline: AtomicU64::new(0),
            none_taken: std::sync::atomic::AtomicBool::new(false),
            dials: AtomicU64::new(0),
            #[cfg(feature = "test-hooks")]
            loses_close_reasons: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// The device that let this home into `session` on this client's
    /// machine, as this home's daemon keeps it now (the letter),
    /// asked again each time (as it was last listed, when it can't be
    /// asked); none on this machine's own socket, and none kept.
    pub(crate) async fn letter_for(&self, session: u64) -> Option<[u8; 32]> {
        let Way::Remote(remote) = &self.way else { return None };
        self.list_again(remote).await;
        let listed = remote.listed.lock().unwrap();
        yori_proto::letter::letter_for(&listed.letters, session).map(|letter| letter.device)
    }

    /// A fresh request id.
    pub fn id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// The connection now, or why there is none.
    pub fn current(&self) -> Result<Arc<Link>, Error> {
        match self.link.borrow().clone() {
            Some(link) if !link.is_gone() => Ok(link),
            _ => Err(self.why.lock().unwrap().clone()),
        }
    }

    /// The next connection that isn't `old`: `None` once the client is gone.
    pub async fn next_link(&self, old: Option<&Arc<Link>>) -> Option<Arc<Link>> {
        let mut link = self.link.subscribe();
        let fresh = |l: &Option<Arc<Link>>| {
            l.as_ref().is_some_and(|l| !l.is_gone() && old.is_none_or(|old| !Arc::ptr_eq(l, old)))
        };
        link.wait_for(fresh).await.ok()?.clone()
    }

    /// Ask the daemon, on the connection now.
    async fn ask(&self, msg: impl FnOnce(u64) -> ClientMsg) -> Result<ServerMsg, Error> {
        let link = self.current()?;
        let id = self.id();
        link.ask(id, msg(id)).await.map_err(|e| self.after_close(e))
    }

    pub fn can(&self, feature: Feature) -> bool {
        let has = |name: &str| self.capabilities.lock().unwrap().iter().any(|c| c == name);
        match feature {
            Feature::Sessions => has("sessions"),
            Feature::Keep => has("keep"),
            Feature::Pairing => has("pairing"),
            Feature::Structure => has("structure"),
            Feature::Program => has("program"),
            Feature::LeaveForGood => has("leave-for-good"),
            Feature::History => has("history"),
            Feature::Exec => has("exec"),
            Feature::Update => has("update"),
            Feature::Asks => has("asks"),
            Feature::Roles => has("roles"),
            Feature::ControlNews => has("control-news"),
            Feature::AccessNews => has("access-news"),
            Feature::SessionHistory => has("session-history"),
            Feature::AgentList => has("agent-list"),
            Feature::Seen => has("seen"),
            Feature::Orchestrate => has("orchestrate"),
            Feature::Shared => has("shared"),
            Feature::PrivateMove => has("private-move"),
            Feature::MachineSeen => has("machine-seen"),
            Feature::NearbyPushed => has("nearby-pushed"),
            Feature::Release => has("release"),
            Feature::Worktrees => has("worktree-sizes"),
            Feature::Conversation => has("conversation"),
            Feature::Relays => has("relay"),
            Feature::Chat => has("chat"),
        }
    }

    /// Session histories' news ([`Core::history`]).
    pub fn subscribe_history(&self) -> tokio::sync::broadcast::Receiver<crate::HistoryNews> {
        self.history.subscribe()
    }

    /// Who has access changing, as counted ([`Core::access`]).
    pub fn subscribe_access(&self) -> watch::Receiver<u64> {
        self.access.subscribe()
    }

    pub fn subscribe(&self) -> watch::Receiver<Vec<Session>> {
        self.sessions.subscribe()
    }

    pub fn subscribe_pins(&self) -> watch::Receiver<Option<crate::Pins>> {
        self.pins.subscribe()
    }
}

/// Who this client says it is: the user's name, as the command line says.
fn default_name() -> String {
    std::env::var("USER").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| "yori".into())
}

pub(crate) fn role(role: proto::Role) -> Role {
    match role {
        proto::Role::Viewer => Role::Viewer,
        proto::Role::Editor => Role::Editor,
        proto::Role::Owner => Role::Owner,
    }
}

#[cfg(test)]
mod tests;
