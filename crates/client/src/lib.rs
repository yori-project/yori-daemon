//! `yori-client`: the app's only way to a daemon, and `yori
//! attach`'s (D27): the plumbing both share, so they can't
//! disagree, down to who is at an attached terminal ([`Presence`]). It owns
//! the connections to this machine's daemon: sessions and their terminals,
//! starting, ending and removing terminals, attaching to them (input,
//! resizing, taking and handing back control, the terminal's bytes), the
//! list kept current for the sidebar, and reconnecting by itself when the
//! daemon restarts. It finds and starts the daemon when none runs,
//! as the command line does, and never stops, signals or restarts
//! one, or a holder.
//!
//! It owns no screens and nothing of the UI: terminal bytes pass through
//! unparsed, and each pane feeds them to its own `yori_vt::Screen`.
//! What a person finds in the lines a client holds is its too ([`find`]), so
//! every client finds alike. Everything it hands out is its own types, never
//! `yori-proto`'s, so a protocol change stays inside it: it speaks protocol
//! version 23 (`v17`; it moved from 4 to 5 with members' fingerprints,
//! `lost (kept)` terminals and `keep` left to the daemon's setting, to 6
//! with other machines, to 7 with invites, to 9 with the structure
//! documents: each session's tabs and splits, and each machine's pins, to
//! 10 with each terminal's foreground program, to 11 with leaving a session
//! for good, to 12 with history before attaching, to 13 saying which
//! client each connection is and keeping what a machine said when it
//! refused this home's key, to 14, told when the machines this home dials
//! change, to 15 with the SSH address each is opened in an editor over, to
//! 16 with who looks at each terminal now, to 17 with updates, to 18, 19
//! and 20 with asks, roles and the daemon telling what only it knows, to
//! 21 with each agent's status, to 22 with each session's history and the
//! terminal's id in `Attached`, to 23 with each terminal's agent status in
//! the listing, and to 25 with orchestration: helpers, typing and reading
//! as an agent, and the turn each was last asked at), the only one the
//! daemon serves, on one connection with a

//! channel for each attached terminal; the contract tests
//! (`tests/contract.rs`) say what the app may rely on.
//!
//! It runs on a tokio runtime of its own, on its own thread. Its futures
//! and channels need no runtime of the caller's, so the app awaits them
//! on its own executor and never runs tokio code there. Every task belongs
//! to that runtime, which shuts down (cancelling them, closing every
//! connection) once the client, its attachments and its session lists are all
//! dropped; an attachment's task also ends when it is dropped.

#![warn(missing_docs)]

mod access;
pub mod agents;
mod attachment;
pub mod chat;
mod control_news;
mod daemon;
mod dials;
mod error;
#[cfg(feature = "test-hooks")]
pub mod fake;
pub mod files;
pub mod find;
pub mod git;
pub mod history;
mod key_address;
#[expect(dead_code, reason = "frozen ahead of the client's readers of format 1, which are built next and use it")]
pub(crate) mod legacy;
mod machines;
pub mod orchestrate;
mod pairing;
pub mod picked;
mod presence;
pub mod reach;
pub mod session_chat;
mod sessions;
mod sharing;
mod structure;
mod types;
mod v17;
pub mod worktrees;

pub use access::{AccessChanges, Invitation, Joining};
pub use attachment::Attachment;
pub use control_news::{ControlNews, not_now_words};
pub use dials::Dials;
pub use error::Error;
pub use git::GitRead;
pub use history::{EndedSession, Happened, HistoryEntry, HistoryNews, HistoryPage};
pub use key_address::read_key_address;
pub use machines::{MachineList, MachineStates};
pub use pairing::{NearbyWatch, Pairing};
pub use presence::{Presence, called};
pub use sessions::{HistoryNewsList, PinList, SessionList};
pub use sharing::{
    Invite, InviteEnd, InviteEvent, InviteId, JoinFrom, JoinId, Joined, Trusted, TrustedDevice, TrustedMember,
    Untrusting,
};
pub use structure::{
    Arrange, Axis, Group, GroupId, Node, PaneId, Pin, PinEdit, PinId, PinItem, Pinned, Pins, Ratio, SplitId, Structure,
    Tab, TabId,
};
pub use types::{
    Agent, AskEnd, Code, ControlHow, ControlMove, DirectPaths, Event, Exec, ExecOutput, Feature, Fingerprint,
    GivenSession, Gives, MAX_SSH_ADDRESS, Machine, MachineRelay, MachineState, Member, MemberId, Nearby, NearbyEvent,
    PairPeer, PairWith, PairingEvent, Path, Person, Program, Role, Session, SessionId, Size, SshAddress, StartTerminal,
    Started, Terminal, TerminalId, TerminalState, ThisMachine, seen_changes, seen_words,
};
pub use v17::direct_paths::DirectPathsTold;
pub use v17::release::LatestRelease;
pub use v17::worktrees::{Listed as ListedWorktrees, Measured as MeasuredWorktrees};
pub use yori_proto::relay::NoRelay;
pub use yori_proto::{AgentNeeds, AgentState, AgentStatus, Build, Conversation, UpdateEnd, UpdateReport};
// How a program's own text is cleaned and bounded, the same for a status
// report's (the daemon's) and a notification sequence's (the app's).
pub use yori_proto::letter::{Covers, Letter};
pub use yori_proto::{MAX_AGENT_MSG, MAX_AGENT_TITLE, agent_text};

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

/// How to reach a daemon: [`Client::connect_with`].
#[derive(Debug, Clone)]
pub struct Options {
    /// The daemon's home (`YORI_HOME`, by default `~/.yori`).
    pub home: PathBuf,
    /// The name this client is known by in sessions (default: `USER`).
    pub name: Option<String>,
    /// The `yori` that starts the daemon when none runs (default: looked
    /// for in `YORI_BIN`, `~/.local/bin/yori`, then the login shell's
    /// `PATH`).
    pub yori: Option<PathBuf>,
    /// The whole environment that `yori` is started with, `YORI_HOME`
    /// apart (default: this process's). Tests give a clean one, so a
    /// scratch daemon never finds the user manager or the real slice.
    pub env: Option<Vec<(OsString, OsString)>>,
    /// Bounds how many machines are dialed at once: every dial of another
    /// machine, the first and each one after its connection ended, waits for
    /// one of its permits, so the app's clients of many machines never dial
    /// more than it allows (default: unbounded).
    pub dialing: Option<Arc<tokio::sync::Semaphore>>,
    /// Whether, once the connection to this machine's daemon has ended
    /// and none comes back, the client starts one again (default: yes,
    /// once nobody has held the home for 2 s: it was stopped for good). `yori
    /// attach` says no: it may be an older build than the one a restart moves
    /// onto, so it only waits for that one. Starting one when none runs at all,
    /// as it connects, is the same either way.
    pub start_again: bool,
    /// What its dials of other machines say, and hear, of the process
    /// (default: nothing said, nothing heard).
    pub dials: Dials,
}

impl Options {
    /// The daemon of `home`, everything else by default.
    pub fn new(home: impl Into<PathBuf>) -> Options {
        let dials = Dials::default();
        Options { home: home.into(), name: None, yori: None, env: None, dialing: None, start_again: true, dials }
    }

    /// The `yori` this client would start the daemon with, where it is
    /// found ([`Options::yori`], `YORI_BIN`, `~/.local/bin/yori`, the login
    /// shell's `PATH`): what the app runs `yori connect` with, so a terminal
    /// whose `PATH` lacks it still finds it.
    pub async fn find_yori(&self) -> Option<PathBuf> {
        daemon::Daemon::new(self.home.clone(), self.yori.clone(), self.env.clone()).find_yori().await
    }
}

/// `text` from another machine (a name it calls itself, an address it
/// announced) made safe to show: unsafe characters as spaces, cut at a
/// bound. Everything a peer says goes through it before it
/// is drawn.
pub fn peer_text(text: &str) -> String {
    yori_net::name::peer_text(text)
}

/// The machine `who` names among `all`: its name, or a unique prefix of at
/// least 8 hex digits of its fingerprint; anything else is refused, listing
/// the machines there are.
fn pick<'a>(all: &'a [yori_proto::MachineInfo], who: &str) -> Result<&'a yori_proto::MachineInfo, Error> {
    if let picked::Picked::One(m) = picked::picked(all, who, |m| Some(m.name.as_str()), |m| m.fingerprint.hex()) {
        return Ok(m);
    }
    let names: Vec<&str> = all.iter().map(|m| m.name.as_str()).collect();
    Err(Error::NotAnswered(match names.as_slice() {
        [] => format!("no machine is called {who:?}: this home dials no machines yet"),
        names => format!("no machine is called {who:?} (the machines this home dials: {})", names.join(", ")),
    }))
}

/// How long a client of another machine, once dropped, waits for its
/// connection's close to go out, on a thread of its own.
const CLOSE_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// The client's runtime: shut down when the last of the client, its
/// attachments and its session lists is dropped, after aborting the
/// long-lived tasks it owns (the task that keeps a connection). A client of
/// another machine closes its connection first, telling that machine at
/// once (the far machine's `yori net` lists nothing from
/// this home within 2 s of the app letting go).
struct Runtime {
    rt: Option<tokio::runtime::Runtime>,
    tasks: std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// Another machine's client, whose connection is closed on the way out.
    remote: std::sync::Mutex<Option<std::sync::Weak<v17::Core>>>,
}

impl Runtime {
    fn new() -> Result<Runtime, Error> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("yori-client")
            .enable_all()
            .build()
            .map_err(|e| Error::NoDaemon(format!("starting the client's runtime: {e}")))?;
        Ok(Runtime { rt: Some(rt), tasks: std::sync::Mutex::new(Vec::new()), remote: std::sync::Mutex::new(None) })
    }

    /// Run `f` on the client's runtime and wait for it, from any executor.
    async fn run<T: Send + 'static>(&self, f: impl Future<Output = T> + Send + 'static) -> Result<T, Error> {
        let rt = self.rt.as_ref().ok_or(Error::Closed)?;
        rt.spawn(f).await.map_err(|_| Error::Closed)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        for task in self.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
        let closer = self.remote.lock().unwrap().take().and_then(|c| c.upgrade()).and_then(|c| c.closer());
        // Never blocks, so it may be dropped anywhere, an async task included:
        // a close to send goes out on a thread of its own, which then shuts
        // the runtime down.
        if let Some(rt) = self.rt.take() {
            match closer {
                Some(closer) => {
                    let rt = Arc::new(std::sync::Mutex::new(Some(rt)));
                    let theirs = rt.clone();
                    let spawned = std::thread::Builder::new().name("yori-client-close".into()).spawn(move || {
                        if let Some(rt) = theirs.lock().unwrap().take() {
                            rt.block_on(closer.close(CLOSE_WAIT));
                            rt.shutdown_background();
                        }
                    });
                    // No thread: shut down here, the close unsent.
                    if spawned.is_err()
                        && let Some(rt) = rt.lock().unwrap().take()
                    {
                        rt.shutdown_background();
                    }
                }
                None => rt.shutdown_background(),
            }
        }
    }
}

/// A connection to one machine's daemon. Cheap to share by reference;
/// dropping it leaves every terminal running.
pub struct Client {
    core: Arc<v17::Core>,
    runtime: Arc<Runtime>,
}

impl Client {
    /// Connect to the daemon of `home`, starting it if none runs.
    /// [`Error::NotInstalled`] if none runs and `yori` isn't found.
    pub async fn connect(home: impl Into<PathBuf>) -> Result<Client, Error> {
        Client::connect_with(Options::new(home)).await
    }

    /// [`Client::connect`], with everything that can be chosen.
    pub async fn connect_with(options: Options) -> Result<Client, Error> {
        let runtime = Arc::new(Runtime::new()?);
        let (core, task) = runtime.run(v17::Core::connect(options)).await??;
        runtime.tasks.lock().unwrap().push(task);
        Ok(Client { core, runtime })
    }

    /// Connect to another machine `home` dials: its
    /// name in [`Client::machines`] (or a fingerprint prefix of at least 8
    /// hex digits). The same `Client` as [`Client::connect`]'s, over QUIC,
    /// dialed with `home`'s device key at the addresses `home`'s daemon
    /// keeps for it, by the key it keeps: when the connection ends it is
    /// dialed again at once, then with a growing wait (250 ms doubling to
    /// 30 s), attachments saying [`Event::Reconnecting`] meanwhile and
    /// being redrawn after; a machine that no longer trusts this home's key
    /// says so ([`Error::NotTrusted`]) and is tried no more. This machine's
    /// daemon is reached (and started) first, to read the machine.
    pub async fn connect_to(home: impl Into<PathBuf>, machine: &str) -> Result<Client, Error> {
        Client::connect_to_with(Options::new(home), machine).await
    }

    /// [`Client::connect_to`], with everything that can be chosen.
    pub async fn connect_to_with(options: Options, machine: &str) -> Result<Client, Error> {
        let here = Client::connect_with(options.clone()).await?;
        let core = here.core.clone();
        let all = here.runtime.run(async move { core.machines_as_kept().await }).await??;
        let found = pick(&all, machine)?.clone();
        drop(here);
        let runtime = Arc::new(Runtime::new()?);
        let (core, task) = runtime.run(async move { v17::Core::connect_remote(options, &found).await }).await??;
        runtime.tasks.lock().unwrap().push(task);
        *runtime.remote.lock().unwrap() = Some(Arc::downgrade(&core));
        Ok(Client { core, runtime })
    }

    /// Close this client for good, now: its connection ends, telling the
    /// other machine at once (within 500 ms, on the client's runtime), and
    /// it is never reached again. Every request waiting, and every one
    /// after, is answered [`Error::Closed`], and every attachment ends,
    /// whoever still holds the client (a machine forgotten
    /// is let go of at once, even while a read there is under way).
    pub fn close_now(&self) {
        for task in self.runtime.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
        if let (Some(closer), Some(rt)) = (self.core.close_now(), self.runtime.rt.as_ref()) {
            rt.spawn(async move { closer.close(CLOSE_WAIT).await });
        }
    }

    /// As [`Client::close_now`], and wait (at most 500 ms) until another
    /// machine has been told: for a process about to exit, which would
    /// otherwise leave that machine to find out at its idle timeout.
    pub async fn close(&self) {
        for task in self.runtime.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
        if let Some(closer) = self.core.close_now() {
            let _ = self.runtime.run(async move { closer.close(CLOSE_WAIT).await }).await;
        }
    }

    /// Does this daemon offer `feature`?
    pub fn can(&self, feature: Feature) -> bool {
        self.core.can(feature)
    }

    /// Run a command on the machine without a terminal ([`Feature::Exec`];
    /// protocol.md, Exec), and wait for all of its output (at most 1 MiB of
    /// each stream) and how it ended. The daemon decides: an Owner of the
    /// machine only; anyone else is refused. Dropping the future ends the
    /// command there.
    pub async fn exec(&self, exec: Exec) -> Result<ExecOutput, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.exec(exec).await }).await?
    }

    /// Tests only: drop the connection to the daemon and don't reach it
    /// again until called with `false`, so a test can change things while
    /// this client is away and see it resume.
    #[cfg(feature = "test-hooks")]
    pub fn hold_disconnected(&self, hold: bool) {
        self.core.hold(hold);
    }

    /// Tests only: from now on, this client takes every closing packet's
    /// reason as lost, as if the network dropped it (#231): what a machine
    /// says on a connection's stream is all it hears of why it ended.
    #[cfg(feature = "test-hooks")]
    pub fn lose_close_reasons_for_tests(&self) {
        self.core.lose_close_reasons();
    }

    /// Tests only: as if the machine this client dials had just said
    /// nothing listens there (ICMP "port unreachable"), which anyone can
    /// forge.
    #[cfg(feature = "test-hooks")]
    pub fn told_not_listening_for_tests(&self) {
        self.core.told_not_listening_for_tests();
    }

    /// Tests only: how many times this client got in at the machine it
    /// dials, and how many times it said that machine was offline.
    #[cfg(feature = "test-hooks")]
    pub fn reaches_for_tests(&self) -> (u64, u64) {
        self.core.reaches()
    }

    /// Tests only: how many times a connection in doubt was kept, was
    /// replaced by a fresh one, was ended, and was left to its timers.
    #[cfg(feature = "test-hooks")]
    pub fn doubts(&self) -> (u64, u64, u64, u64) {
        self.core.doubts()
    }

    /// Tests only: how many times the transport was asked to dial the
    /// machine this client reaches.
    #[cfg(feature = "test-hooks")]
    pub fn dials_for_tests(&self) -> u64 {
        self.core.dials()
    }
}
