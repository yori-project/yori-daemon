//! One step of a client's work on a session's chat: the
//! chat folder locked, this home's side of its chats made from its
//! files, and the session's own files. Every step runs from the folder as
//! it is (never from what an earlier step held in memory, which another
//! client of the home may have moved past), and ends by keeping what it
//! took and then writing its state, in that order, before anything it
//! made leaves for the network. The steps themselves are in
//! [`super::look`], [`super::take`], [`super::say`], [`super::change`]
//! and [`super::history`].

use crate::session_chat::events::{ChatEvent, Entry, Failure};
use crate::session_chat::folder::chat::chat_home::{ChatHome, OpenChat, chat_failed, chat_home};
use crate::session_chat::folder::chat::chat_state::{ChatState, ChatStates};
use crate::session_chat::folder::chat::key_packages::KeyPackages;
use crate::session_chat::folder::chat::sent_counters::SentCounterFiles;
use crate::session_chat::folder::chat_folder::{ChatFolder, Locked};
use crate::session_chat::folder::clients::ClientId;
use crate::session_chat::folder::kept_chat::forgotten;
use crate::session_chat::folder::kept_chat::given_up::InChat;
use crate::session_chat::folder::kept_chat::kept::{self, Kept, KeptAt};
use crate::session_chat::folder::kept_chat::kept_reader::KeptReader;
use crate::session_chat::folder::kept_chat::unsent::{self, GivenUp};
use crate::session_chat::folder::sessions::session_files::SessionFiles;
use std::path::PathBuf;
use std::sync::Arc;
use yori_chat::{ChatId, Clock, Stores, Time};

/// Which session's chat, and whose client works it.
#[derive(Clone, Debug)]
pub(crate) struct Place {
    /// The home whose chat folder holds the keys.
    pub(crate) home: PathBuf,
    /// The device key of the session's machine: its chat relay.
    pub(crate) machine: [u8; 32],
    /// The session, by its id.
    pub(crate) session: String,
    /// The client working it ([`ClientMark`](crate::session_chat::folder::clients::ClientMark)):
    /// what it seals is its own while it runs.
    pub(crate) client: ClientId,
    /// When the client began its work on the chat: once this home forgot
    /// the machine after then, every step is refused
    /// ([`forgotten`](crate::session_chat::folder::kept_chat::forgotten)).
    pub(crate) began: Time,
}

/// A step under way: the folder is this client's until it is dropped.
pub(crate) struct Step<'a> {
    pub(crate) place: &'a Place,
    pub(crate) locked: Arc<Locked>,
    pub(crate) states: ChatStates,
    key_packages: KeyPackages,
    pub(crate) home: ChatHome,
    pub(crate) files: SessionFiles,
    pub(crate) now: Time,
}

/// The chat this home holds state for in the session, open.
pub(crate) struct Held {
    pub(crate) id: Vec<u8>,
    pub(crate) chat: OpenChat,
}

impl<'a> Step<'a> {
    /// Waits until no other client of the home works the folder, then
    /// takes its lock and reads this home's side of its chats. Refused
    /// once this home forgot the session's machine after the client
    /// began: nothing more is kept of it.
    pub(crate) fn begin(place: &'a Place, clock: Arc<dyn Clock>) -> Result<Step<'a>, Failure> {
        let locked = Arc::new(ChatFolder::open(&place.home)?.lock()?);
        if forgotten::since_began(&locked, &place.machine, place.began)? {
            return Err(Failure::MachineForgotten);
        }
        let states = ChatStates::new(locked.clone());
        let key_packages = KeyPackages::new(locked.clone());
        let now = clock.now();
        let counters = SentCounterFiles::new(locked.clone());
        let stores = Stores { groups: states.clone(), key_packages: key_packages.clone(), counters };
        let home = chat_home(&locked, &place.home, stores, clock)?;
        let files = SessionFiles::of(&place.machine, &place.session);
        Ok(Step { place, locked, states, key_packages, home, files, now })
    }

    /// Runs `work` as one step: what it gives, and what it is to tell once
    /// done (what its writes replaced of a later release's), told only of
    /// a step that succeeded.
    pub(crate) fn run<T>(
        place: &'a Place,
        clock: Arc<dyn Clock>,
        work: impl FnOnce(&Step<'_>) -> Result<T, Failure>,
    ) -> Result<(T, Vec<ChatEvent>), Failure> {
        let step = Step::begin(place, clock)?;
        let value = work(&step)?;
        Ok((value, step.locked.take_replaced().into_iter().map(ChatEvent::Replaced).collect()))
    }

    /// This home's device key.
    pub(crate) fn me(&self) -> [u8; 32] {
        *self.home.device().device().as_bytes()
    }

    /// The chat this home holds state for in the session, if it does.
    pub(crate) fn held(&self) -> Result<Option<Held>, Failure> {
        let Some(id) = self.files.held_chat(&self.locked)? else { return Ok(None) };
        if self.states.read(&id, |_| ())?.is_none() {
            return Ok(None);
        }
        let chat = self.home.load(&ChatId::from_bytes(id.clone())).map_err(chat_failed)?;
        Ok(Some(Held { id, chat }))
    }

    /// Deletes the state of the chat `id`, which this home is no longer
    /// in. What was kept of it stays, and the messages set aside in it are
    /// kept first, as `how` says: nobody would know of them once it goes.
    /// A running client's too, which whatever shows what became of it
    /// settles ([`unsent::settle`]).
    pub(crate) fn let_go(&self, id: &[u8], how: GivenUp) -> Result<(), Failure> {
        unsent::give_up(&self.locked, &self.states, self.in_chat(id), how)
    }

    /// The chat `chat` of this step's session.
    pub(crate) fn in_chat<'c>(&'c self, chat: &'c [u8]) -> InChat<'c> {
        InChat { files: &self.files, chat }
    }

    /// Changes the state of the chat `id`, which this home holds.
    pub(crate) fn change<T>(&self, id: &[u8], change: impl FnOnce(&mut ChatState) -> T) -> Result<T, Failure> {
        let changed = self.states.change(id, change)?;
        changed.ok_or_else(|| Failure::Folder("a chat's state went while it was worked on".into()))
    }

    /// Ends a step that took something: what it keeps first, then its
    /// state, so a step that dies between the two takes the same thing
    /// again and keeps it once.
    pub(crate) fn finish(&self, chat: &[u8], at: KeptAt, keep: &[Kept]) -> Result<(), Failure> {
        kept::keep(&self.locked, &self.files, chat, at, keep)?;
        self.flush()
    }

    /// Writes every chat state the step changed, then lets go of the key
    /// packages it used: never before, so a client that dies between the
    /// two takes the same welcome again with the same key package.
    pub(crate) fn flush(&self) -> Result<(), Failure> {
        self.states.flush()?;
        self.key_packages.apply_deletions()
    }

    /// What was kept of the session's chat since `reader` last read, from
    /// at most `most_files` of its files, and whether more are unread.
    pub(crate) fn kept_next(&self, reader: &mut KeptReader, most_files: usize) -> Result<(Vec<Entry>, bool), Failure> {
        let taken_of = |chat: &[u8]| self.states.read(chat, |state| state.taken);
        reader.read_next(&self.locked, &self.files, &taken_of, most_files)
    }
}
