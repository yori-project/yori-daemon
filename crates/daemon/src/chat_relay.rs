//! The **chat relay**: this machine relays
//! the chat of each of its sessions. It follows a chat's public state
//! (`yori_chat::ChatRelay`), orders its commits one to an epoch, passes
//! what devices post to every device in the chat, holds it for those away
//! (30 days at most, within bounds), and asks the chat to remove a device
//! whose role in the session was taken away or that fell behind. Not the
//! network relay, which carries connections between machines.
//!
//! Everything it takes, holds and passes is bytes the devices sealed or
//! signed: it holds no key that opens a message, only its own relay key
//! ([`relay_key`]), which signs its requests to remove a device. The
//! session history records nothing of chat: nothing here writes to it.
//!
//! - [`session_chat`]: one session's chat, deciding only.
//! - [`held`]: what is held for which device, and how far each got;
//!   [`held_back`]: when re-add holds end.
//! - [`disk`]: every file operation, behind one interface.
//! - [`store`], [`keeping`]: `state/chat-relay/`, how it is written and
//!   read back.
//! - [`changing`]: a change built on a copy of a chat, written, and only
//!   then in memory (`NotKept` when it wasn't written); [`retrying`]: the
//!   relay's own tries after one, and `ChatAgain(Kept)`.
//! - [`looking`]: a chat's status for a device, `Waits` among it.
//! - [`opening`]: a chat opened, its id beginning with the session's
//!   `next`; [`ending`]: a chat's end, recorded first by one rename;
//!   [`dropping`]: an owner's drop of a stuck chat.
//! - [`requests`], [`watch`]: the protocol's chat requests and a chat's
//!   watch, decided by the connection's grant and key.
//! - [`upkeep`]: what the daemon tells the relay as things change;
//!   [`untold`]: what a change tells the watches once the lock is let go.
//!
//! A session has one chat: the first owner's device to open one opens it.
//! It is deleted, with everything held, when its session ends, and when
//! no owner's device in it can follow it any more (each lost its role or
//! fell behind), so the next to open chat starts one afresh.
//!
//! Who has a role is read under the relay's lock as each change is
//! decided ([`RolesOf`]). While it can't be read (the trust store is left
//! alone: a later release's, or one needing a feature this release lacks)
//! nothing is changed and nobody is asked out.

mod bounds;
mod changing;
pub(crate) mod disk;
mod dropping;
mod ending;
mod file_values;
mod held;
mod held_back;
mod keeping;
mod looking;
mod machine_changes;
mod machine_room;
mod opening;
mod relay_key;
mod requests;
mod retrying;
mod session_chat;
mod store;
#[cfg(test)]
mod tests;
mod untold;
mod upkeep;
mod watch;

use untold::Untold;

use bounds::Bounds;
pub(crate) use bounds::SMALL_CHAT_BOUNDS_NOTE;
pub use bounds::{CHAT_BOUNDS_VAR, ChatBounds};
use session_chat::Roles;
pub(crate) use store::file_kinds;

use crate::log::{Log, log};
use anyhow::{Result, anyhow};
use bytes::Bytes;
use disk::Disk;
use retrying::Retry;
use session_chat::{Keys, Posted, Relaying, SessionChat};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use store::Store;
use tokio::sync::watch as told;
use yori_chat::{Clock, Time};
use yori_net::DeviceKey;
use yori_proto::chat_id::Next;
use yori_proto::{
    CannotFollow, ChatDevice, ChatItem, ChatPost, ChatRefusal, ChatStatus, FileLeftAlone, FileSetAside, WhyWaits,
};

/// The machine's own clock.
pub(crate) struct WallClock;

impl Clock for WallClock {
    fn now(&self) -> Time {
        Time::from_unix_millis((crate::history::wall_clock())())
    }
}

/// Who has a role in a session now, or `None` while that can't be read.
pub(crate) type RolesOf = Arc<dyn Fn(u64) -> Option<Roles> + Send + Sync>;

/// Each session as its chat goes by now ([`SessionNow`]). Asked under the
/// relay's lock, once for each look or request: a session is removed
/// before its chat is told it ended, so whatever asks after that is
/// refused, and whatever asked before is undone by the end.
pub(crate) type SessionNowOf = Arc<dyn Fn(u64) -> SessionNow + Send + Sync>;

/// A session as its chat goes by now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionNow {
    Lives,
    Ended,
    /// This daemon doesn't hold it, and it may be there still (a later
    /// release keeps it, or which sessions are there couldn't be read):
    /// its chat waits, as `why` says, and nothing of it is let go.
    MayBeThere(WhyWaits),
}

/// What a machine's relays go by.
pub(crate) struct Setup {
    pub clock: Arc<dyn Clock>,
    pub bounds: Bounds,
    pub roles: RolesOf,
    pub session_now: SessionNowOf,
    pub log: Log,
    /// Where its files are written.
    pub disk: Arc<dyn Disk>,
}

/// A session's chat as a device's watch sees it now.
pub(crate) struct Look {
    pub status: ChatStatus,
    /// What the device is owed that its watch hasn't sent, oldest first.
    pub items: Vec<ChatItem>,
    /// The order of the newest item it is owed and hasn't taken, sent or
    /// not (0 for none).
    pub held: u64,
}

/// A chat request's answer: done, or refused as a value with nothing
/// changed. An `Err` around it is the relay failing, in words.
pub(crate) type Answer<T> = Result<Result<T, ChatRefusal>>;

/// What a session's watches wait on: it changes with each change to its
/// chat.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Woken {
    /// How many times its chat changed.
    pub changes: u64,
    /// How many times its devices were told they may ask again what was
    /// refused `NotKept` (`ChatAgain(Kept)`).
    pub kept_again: u64,
    /// How many times a handover failed and the daemon carried on, so
    /// what was refused `Restarting` may be asked again
    /// (`ChatAgain(Unsealed)`).
    pub unsealed: u64,
    /// How many times the machine had room again after its devices were
    /// refused `MachineFull` (`ChatAgain(Room)`).
    pub room_again: u64,
}

/// Every chat this machine relays, by session.
pub(crate) struct ChatRelays {
    inner: Mutex<Inner>,
    wakes: Mutex<BTreeMap<u64, told::Sender<Woken>>>,
    /// Told each time a device may have been held back.
    hold_news: Arc<tokio::sync::Notify>,
    /// Counts the times the chats left alone or set aside may have changed.
    files_news: told::Sender<u64>,
    log: Log,
}

struct Inner {
    /// Where the relay key is kept; `None`: nothing outlives the daemon.
    home: Option<PathBuf>,
    /// The relay key and identity, or why this machine relays no chat.
    keys: Result<Arc<Keys>, String>,
    /// Each session's chat, exactly as last written.
    chats: BTreeMap<u64, SessionChat>,
    /// The sessions whose kept chat is a later release's (a newer file
    /// major, or a feature this release lacks): never opened anew over it,
    /// never written; each with its file that is.
    too_new: BTreeMap<u64, FileLeftAlone>,
    /// The sessions whose kept chat couldn't be had back when it was read,
    /// and why it waits: read again at each ask and tending.
    left_alone: BTreeMap<u64, WhyWaits>,
    /// Each chat found damaged and set aside, and where its copy went.
    set_aside: Vec<FileSetAside>,
    store: Option<Store>,
    clock: Arc<dyn Clock>,
    bounds: Bounds,
    roles: RolesOf,
    /// A session that ended is never given a chat or a `next` again.
    session_now: SessionNowOf,
    /// A handover took the files, or the daemon stopped writing: nothing
    /// is changed any more.
    sealed: bool,
    /// Each session's next chat id's first half, for a session with no
    /// chat: chosen from the system's random source when first asked,
    /// forgotten as a chat is opened under it, at the session's end and
    /// at every end of its chat, and never written.
    next: BTreeMap<u64, Next>,
    /// The sessions whose chat's end couldn't be recorded, and the last
    /// failure said of it: said once for as long as it stays the same.
    unended: BTreeMap<u64, String>,
    /// Why each session's chat waits, and since when by the relay's clock
    /// (milliseconds since 1970), as this daemon first found it so.
    waiting_since: BTreeMap<u64, (WhyWaits, u64)>,
    /// The sessions whose devices were refused `NotKept` since their
    /// watches were last told `ChatAgain(Kept)`, an open's among them, and
    /// when the relay tries a write of each again.
    refused_since: BTreeMap<u64, Retry>,
    /// Told as a session is added to `refused_since`.
    retry_news: Arc<tokio::sync::Notify>,
    /// The sessions whose devices were refused `MachineFull` since their
    /// watches were last told `ChatAgain(Room)`.
    wants_room: BTreeSet<u64>,
    /// What the watches are to be told once the lock is let go.
    untold: Untold,
}

impl ChatRelays {
    /// The relays of the machine `device_key` names. With a `home`, they
    /// relay nothing until what it keeps is read ([`ChatRelays::load`]).
    pub fn new(home: Option<&Path>, device_key: Result<DeviceKey, String>, setup: Setup) -> Arc<ChatRelays> {
        let keys = match home {
            Some(_) => Err("its chats aren't read yet".to_string()),
            None => relay_key::load_or_make(None).and_then(|key| Ok(relay_key::bound(key, &device_key?))),
        };
        let inner = Inner {
            home: home.map(Path::to_path_buf),
            keys,
            chats: BTreeMap::new(),
            too_new: BTreeMap::new(),
            left_alone: BTreeMap::new(),
            set_aside: Vec::new(),
            store: home.map(|home| Store::new(home, setup.disk.clone())),
            clock: setup.clock,
            bounds: setup.bounds,
            roles: setup.roles,
            session_now: setup.session_now,
            sealed: false,
            next: BTreeMap::new(),
            unended: BTreeMap::new(),
            waiting_since: BTreeMap::new(),
            refused_since: BTreeMap::new(),
            retry_news: Arc::default(),
            wants_room: BTreeSet::new(),
            untold: Untold::default(),
        };
        Arc::new(ChatRelays {
            inner: Mutex::new(inner),
            wakes: Mutex::default(),
            hold_news: Arc::default(),
            files_news: told::channel(0).0,
            log: setup.log,
        })
    }

    /// Read the home's relay key (made if it has none) and the chats kept
    /// there: blocks on the disk.
    pub fn load(&self, device_key: Result<DeviceKey, String>) {
        let mut inner = self.inner.lock().unwrap();
        let (Some(home), Some(store)) = (&inner.home, &inner.store) else { return };
        let key = relay_key::load_or_make(Some((home, store.disk())));
        inner.keys = key.and_then(|key| Ok(relay_key::bound(key, &device_key?)));
        if let Err(why) = &inner.keys {
            log!(self.log, "yori: this machine relays no chat: {why}");
        }
        inner.read_all(&self.log);
    }

    /// Each kind of file of the chats kept that is a later release's, and
    /// why: left alone, for the daemon's status to say.
    pub fn left_alone(&self) -> Vec<FileLeftAlone> {
        self.inner.lock().unwrap().too_new.values().cloned().collect()
    }

    /// Each chat found damaged and set aside, and where its copy went.
    pub fn set_aside(&self) -> Vec<FileSetAside> {
        self.inner.lock().unwrap().set_aside.clone()
    }

    /// Told of every change to `session`'s chat.
    fn changes(&self, session: u64) -> told::Receiver<Woken> {
        self.wakes.lock().unwrap().entry(session).or_insert_with(|| told::channel(Woken::default()).0).subscribe()
    }

    /// As [`ChatRelays::changes`], unless `not_ended`, asked once they are
    /// subscribed, says the session ended: then nothing (its end was told
    /// before, or will be to what was subscribed before), and nothing is
    /// left of it here that no watch waits on.
    pub fn changes_if(&self, session: u64, not_ended: impl FnOnce() -> bool) -> Option<told::Receiver<Woken>> {
        let changes = self.changes(session);
        if not_ended() {
            return Some(changes);
        }
        drop(changes);
        let mut wakes = self.wakes.lock().unwrap();
        if wakes.get(&session).is_some_and(|wake| wake.receiver_count() == 0) {
            wakes.remove(&session);
        }
        None
    }

    /// `session`'s watches look again.
    pub fn woke(&self, session: u64) {
        if let Some(wake) = self.wakes.lock().unwrap().get(&session) {
            wake.send_modify(|woken| woken.changes += 1);
        }
    }

    /// Whether this machine keeps a chat of `session`: open, or one it
    /// can't have back now.
    pub fn keeps(&self, session: u64) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.chats.contains_key(&session)
            || inner.too_new.contains_key(&session)
            || inner.left_alone.contains_key(&session)
    }

    /// `device` posts to `session`'s chat.
    pub fn post(&self, session: u64, device: &ChatDevice, post: ChatPost) -> Answer<Posted> {
        self.change_in_room(session, |chat, roles, room| chat.post(device, post, roles, room))
    }

    /// These are `device`'s key packages for `session`'s chat now.
    pub fn give_key_packages(&self, session: u64, device: ChatDevice, packages: Vec<Bytes>) -> Answer<()> {
        self.change(session, |chat, _| chat.give_key_packages(device, packages))
    }

    /// One key package of `device`, for `asker` to add it with.
    pub fn take_key_package(&self, session: u64, asker: &ChatDevice, device: &ChatDevice) -> Answer<Bytes> {
        self.change(session, |chat, roles| match roles.owns_the_machine(asker) {
            true => chat.take_key_package(asker, device, roles),
            false => Err(ChatRefusal::OwnersOnly),
        })
    }

    /// `device` can't follow `session`'s chat `chat`, as `why` says, at
    /// `epoch`: it is asked out of it as one behind, and held back from
    /// being let in again. Nothing changes when it isn't the session's
    /// chat now.
    pub fn cannot_follow(
        &self,
        session: u64,
        device: &ChatDevice,
        chat: &[u8],
        (epoch, why): (u64, CannotFollow),
    ) -> Answer<()> {
        let answer = self.change(session, |now, roles| match now.is(chat) {
            true => now.cannot_follow(device, epoch, why, roles),
            false => Ok(()),
        });
        // Whoever waits for the next hold to end looks again.
        self.hold_news.notify_one();
        answer
    }

    /// `device` took every item of `session`'s chat `chat` up to
    /// `through`: nothing changes when it isn't the session's chat now.
    pub fn taken(&self, session: u64, device: &ChatDevice, chat: &[u8], through: u64) -> Answer<()> {
        self.change(session, |now, _| {
            if now.is(chat) {
                now.taken(device, through);
            }
            Ok(())
        })
    }

    /// `device`'s person read `session`'s chat `chat` through `through`:
    /// nothing changes when it isn't the session's chat now.
    pub fn read(&self, session: u64, device: &ChatDevice, chat: &[u8], through: u64) -> Answer<()> {
        self.change(session, |now, roles| {
            if now.is(chat) {
                now.read(device, through, roles);
            }
            Ok(())
        })
    }
}

impl Inner {
    fn keys(&self) -> Result<Arc<Keys>> {
        self.keys.clone().map_err(|why| anyhow!("this machine relays no chat: {why}"))
    }

    /// The pieces a chat of this machine is relayed by.
    fn relaying(&self) -> Result<Relaying> {
        Ok(Relaying { keys: self.keys()?, clock: self.clock.clone(), bounds: self.bounds })
    }
}
