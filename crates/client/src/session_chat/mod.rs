//! Chat in a session, end to end: the client does every
//! step of the chat's cryptography (MLS, through `yori-chat`), for the
//! app and `yori chat` alike, and keeps the home's chat key, each chat's
//! state and what it keeps of each chat in the home's chat folder
//! ([`folder`]), which no daemon opens. The session's machine only
//! orders and carries what this client sealed ([`crate::chat`]).
//!
//! [`crate::Client::chat`] opens a session's chat: a [`SessionChat`],
//! whose runner ([`runner`]) watches the chat on the session's machine
//! and does what it calls for, step by step ([`work`]). The first home
//! to open a session's chat makes it; every other gives key packages and
//! waits to be let in. A device this home's client let in (an
//! invite it confirmed) is added by that client by itself, and passed
//! the whole chat it keeps; any other device waits until a
//! person adds it ([`SessionChat::add`]).
//!
//! **One client at a time.** Every step locks the chat folder, reads
//! what it needs from the files, writes what it changed and lets go,
//! before anything it made leaves for the network. So the app and a
//! `yori chat` of one home, run at once, never seal from one state: the
//! second waits for the lock (a step is a few file reads and one MLS
//! step, never the network), then works from what the first wrote.

mod events;
mod folder;
#[cfg(test)]
mod golden;
pub(crate) mod invitations;
mod names;
mod order;
mod outcomes;
pub(crate) mod pairings;
mod requests;
mod runner;
#[cfg(test)]
mod scratch;
mod shown;
mod status;
mod work;

/// The chat folder's kinds of file as they lie on disk.
pub fn file_kinds() -> Vec<yori_proto::keeping::FileKind> {
    folder::file_kinds()
}

pub use events::{
    ChatEvent, ChatFileKind, Entry, Failure, Happened, MessageNumber, Placed, Refused, Remover, Replaced,
};
pub use folder::sessions::let_in::{LetIn, let_in};
pub use names::{DeviceName, DeviceNames};
pub use order::in_order;
pub use requests::ChatRequests;
pub use shown::shown;
pub use status::{ChatStatus, LetInBy, Restart, Standing};

/// What this home keeps of the chats of the machine with the device key
/// `machine` is deleted at once: the command line's `yori machines
/// rm` forgot it (`Client::forget` does it itself).
pub fn forget_machine_chats(home: &std::path::Path, machine: &[u8; 32]) -> Result<(), Failure> {
    folder::kept_chat::retention::machine_forgotten(home, machine, WallClock.now())
}
pub use outcomes::{NotAccepted, NotAdded, NotRemoved, NotSent, Passing, Said};

use crate::chat::DeviceKey;
use crate::{Client, Error, SessionId};
use runner::Start;
use std::sync::Arc;
use tokio::sync::mpsc;
use yori_chat::{Clock, Time};

/// How many of the caller's requests wait for the runner.
const COMMANDS_QUEUE: usize = 64;

/// How many events wait for the caller to read them: past it, the runner
/// holds what it has to say as little as it can, and never waits for the
/// caller (`runner::untold`).
const EVENTS_QUEUE: usize = 16;

impl Client {
    /// Open `session`'s chat, as this home: on this client's
    /// machine, which relays it. `session` is the session's name or id:
    /// the chat is kept by the id the machine resolves it to. Its events
    /// say first as much of what this home kept before as `backlog` asks
    /// for, then what is kept and where this home stands
    /// ([`SessionChat::next`]); it sends, and adds a waiting device.
    /// Dropping it stops this client's work on the chat: what the machine holds
    /// for this home waits there for the next client.
    pub fn chat(&self, session: &SessionId, backlog: Backlog) -> Result<SessionChat, Error> {
        let (commands, commands_rx) = mpsc::channel(COMMANDS_QUEUE);
        let (told, events) = mpsc::channel(EVENTS_QUEUE);
        let start = Start {
            core: self.core.clone(),
            home: self.core.chat_home().to_path_buf(),
            machine: self.core.machine_key()?,
            asked: session.as_str().to_string(),
            clock: Arc::new(WallClock),
            events: told,
            backlog,
        };
        self.runtime.rt.as_ref().ok_or(Error::Closed)?.spawn(runner::start(start, commands_rx));
        let (open, open_rx) = tokio::sync::watch::channel(());
        let requests = ChatRequests::new(commands, open_rx, self.runtime.clone());
        Ok(SessionChat { requests, events, _open: open })
    }
}

impl Client {
    /// The sessions of this client's machine whose chat this home holds:
    /// one a client of the home opened chat in, whose end it hasn't learned, by
    /// id. An app opens them as it starts, so their unread counts and
    /// notifications show; a session's chat this home never opened isn't among
    /// them.
    pub async fn chats_held(&self) -> Result<Vec<SessionId>, Error> {
        let (home, machine) = (self.core.chat_home().to_path_buf(), self.core.machine_key()?);
        let read = move || folder::sessions::session_files::sessions_held(&home, &machine);
        let held = self.runtime.run(async move { tokio::task::spawn_blocking(read).await }).await?;
        let held = held.map_err(|_| Error::Closed)?.map_err(|failure| Error::NotAnswered(failure.to_string()))?;
        Ok(held.into_iter().map(SessionId::new).collect())
    }
}

impl Client {
    /// Tests only: the device this client takes as who let its home into
    /// `session` (by id) on its machine, as a welcome there reads it.
    #[cfg(feature = "test-hooks")]
    pub async fn letter_for_tests(&self, session: u64) -> Option<[u8; 32]> {
        self.core.letter_for(session).await
    }
}

/// Tests only, in a client built with the `test-hooks` feature: a file of
/// this name in a home's chat folder (`YORI_HOME/chat/`) damages the next
/// commit to follow that home's client takes, as if a member sealed its
/// parts badly: the home can't take it.
#[cfg(feature = "test-hooks")]
pub const DAMAGE_NEXT_COMMIT: &str = "test-damage-next-commit";

/// Tests only: when a client dies while it sends
/// ([`SessionChat::die_while_sending_for_tests`]).
#[cfg(feature = "test-hooks")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dying {
    /// Once the message is sealed and set aside, before it is posted.
    BeforePosting,
    /// Once the machine took it, before its answer is heard.
    BeforeHearingBack,
}

/// How much of what this home kept of a chat before is told as it opens
/// ([`Client::chat`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backlog {
    /// Everything kept.
    All,
    /// The last this many entries.
    Last(usize),
    /// Nothing: only what is kept from now on (a client that only sends).
    Nothing,
}

/// The machine `who` names is reached no more (`Client::forget`): what
/// this home keeps of its sessions' chats is deleted at once.
pub(crate) async fn forget_machine(core: &crate::v17::Core, who: &str) -> Result<(), Error> {
    // One this home doesn't dial is the daemon's to refuse, in its words.
    let kept = core.machines_as_kept().await?;
    let key = crate::pick(&kept, who).ok().map(|machine| machine.key);
    core.forget(who).await?;
    let Some(key) = key else { return Ok(()) };
    let home = core.chat_home().to_path_buf();
    let forgotten = tokio::task::spawn_blocking(move || forget_machine_chats(&home, &key)).await;
    forgotten.map_err(|_| Error::Closed)?.map_err(|failure| Error::NotAnswered(failure.to_string()))
}

/// The machine `core` reaches lets this home in no more (its
/// `CutOff`): every chat this home holds of it is given up in one step,
/// whether or not one of them is open here. A home that never chatted
/// keeps no chat folder, and none is made.
pub(crate) async fn machine_cut_off(core: &crate::v17::Core) -> Result<(), Error> {
    let (home, machine) = (core.chat_home().to_path_buf(), core.machine_key()?);
    let give_up = move || {
        if !folder::chat_folder::ChatFolder::exists(&home) {
            return Ok(());
        }
        let locked = Arc::new(folder::chat_folder::ChatFolder::open(&home)?.lock()?);
        let states = folder::chat::chat_state::ChatStates::new(locked.clone());
        folder::kept_chat::retention::machine_gone(&locked, &states, &machine, WallClock.now())
    };
    let given_up = tokio::task::spawn_blocking(give_up).await;
    given_up.map_err(|_| Error::Closed)?.map_err(|failure| Error::NotAnswered(failure.to_string()))
}

/// A session's chat, open on a client ([`Client::chat`]). Dropping it
/// stops this client's work on the chat.
pub struct SessionChat {
    requests: ChatRequests,
    events: mpsc::Receiver<ChatEvent>,
    /// Dropped with the chat: every handle to its requests then answers
    /// `Closed` at once, whatever the runner is still busy with.
    _open: tokio::sync::watch::Sender<()>,
}

impl SessionChat {
    /// What happens next; `None` once nothing more comes (after
    /// [`ChatEvent::Ended`] or [`ChatEvent::Failed`]).
    pub async fn next(&mut self) -> Option<ChatEvent> {
        self.events.recv().await
    }

    /// Tests only: stop this client's work on the chat, as dropping it
    /// does, and return once its runner has stopped: a step it was in
    /// the middle of is done, its client's mark is gone, and nothing of it
    /// writes to the home's chat folder any more. A handle to its requests
    /// kept elsewhere keeps it running.
    #[cfg(feature = "test-hooks")]
    pub async fn close_for_tests(self) {
        let SessionChat { requests, mut events, _open } = self;
        drop((requests, _open));
        // The runner holds the other end until its mark is gone.
        while events.recv().await.is_some() {}
    }

    /// A handle to ask what this chat's methods ask, while
    /// [`SessionChat::next`] is being read: it answers `Err(Error::Closed)`
    /// once the chat is dropped.
    pub fn requests(&self) -> ChatRequests {
        self.requests.clone()
    }

    /// As [`ChatRequests::send`].
    pub async fn send(&self, text: impl Into<String>) -> Result<Result<Said, NotSent>, Error> {
        self.requests.send(text).await
    }

    /// As [`ChatRequests::add`].
    pub async fn add(&self, device: DeviceKey) -> Result<Result<(), NotAdded>, Error> {
        self.requests.add(device).await
    }

    /// As [`ChatRequests::accept`].
    pub async fn accept(&self, device: DeviceKey) -> Result<Result<(), NotAccepted>, Error> {
        self.requests.accept(device).await
    }

    /// As [`ChatRequests::remove`].
    pub async fn remove(&self, device: DeviceKey) -> Result<Result<(), NotRemoved>, Error> {
        self.requests.remove(device).await
    }

    /// As [`ChatRequests::drop_stuck`].
    pub async fn drop_stuck(&self) -> Result<Result<(), crate::chat::Refusal>, Error> {
        self.requests.drop_stuck().await
    }

    /// As [`ChatRequests::read`].
    pub async fn read(&self, through: u64) -> Result<(), Error> {
        self.requests.read(through).await
    }

    #[cfg(feature = "test-hooks")]
    /// As [`ChatRequests::die_while_sending_for_tests`].
    pub async fn die_while_sending_for_tests(&self, text: &str, dying: Dying) -> Result<(), Error> {
        self.requests.die_while_sending_for_tests(text, dying).await
    }

    /// As [`ChatRequests::passing`].
    pub async fn passing(&self, device: DeviceKey) -> Result<Passing, Error> {
        self.requests.passing(device).await
    }
}

/// The system clock, which a chat's messages are timed by and key
/// packages' lifetimes checked against: it enters here, at the edge.
struct WallClock;

impl Clock for WallClock {
    fn now(&self) -> Time {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        Time::from_unix_millis(u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
    }
}
