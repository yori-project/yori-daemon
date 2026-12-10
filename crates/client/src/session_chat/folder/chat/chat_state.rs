//! What a home keeps of one chat it is in: the MLS
//! library's state (no past epoch's keys reach it: the chat crate keeps
//! none), and beside
//! it, in the same file, what this crate must not lose between two steps (how far the chat was
//! taken, what was sent and not yet seen ordered, the change that waits).
//!
//! One file a chat, `chats/<id>/state`, written whole. A step's writes
//! are staged in memory and reach the file together at
//! [`ChatStates::flush`], which every step calls before anything it made
//! leaves for the network and after what it took is in the kept chat:
//! so a step that dies half way is taken again from the state before
//! it, and nothing is sealed twice from one state.
//!
//! The file says the file major it was written in ([`file`]): a later
//! release's (a newer major, or one needing a feature this release lacks)
//! is refused in words and left as it is, and one that can't be read is
//! moved aside, with why beside it, so the home holds nothing of that chat
//! and starts afresh there, as a home whose chat folder was lost does. What
//! a later release wrote that this one doesn't understand is written back
//! with every flush.

pub(in crate::session_chat::folder) mod file;

use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat_file::{Loaded, Opened};
use crate::session_chat::folder::chat_folder::{Locked, hex};
use crate::session_chat::folder::clients::ClientId;
use crate::wire::yori::files::m1 as wire;
use file::CHAT_STATE;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use yori_chat::store::{EpochRecord, GroupState, GroupStateStorage};
use yori_chat::{ChatId, ChatMessage};
use yori_proto::keeping::Kept;
use zeroize::Zeroizing;

/// One chat's state file.
#[derive(Clone, Default)]
#[cfg_attr(test, derive(Debug))]
pub(crate) struct ChatState {
    group: Vec<u8>,
    /// The order of the last item of the chat relay's that was taken and
    /// kept: an item at or before it is never taken twice.
    pub(crate) taken: u64,
    /// How this home came into the chat, unless it made it.
    pub(crate) joined: Option<JoinedBy>,
    /// The chat was opened: this home's opening of it was answered
    /// `Done`, a status showed it as the session's, or this home joined
    /// it. Until then, one this home made is stillborn if it goes.
    pub(crate) opened: bool,
    /// Messages this home sealed that haven't come back ordered.
    pub(crate) unordered: Vec<Unordered>,
    /// The commit this home built that hasn't come back.
    pub(crate) change: Option<WaitingChange>,
    /// The device this home is letting in.
    pub(crate) adding: Option<Adding>,
    /// A request of the chat relay's waits for a commit.
    pub(crate) asked: bool,
    /// Key packages of waiting devices this home took and hasn't added
    /// with yet: the chat relay gives each device one of another, so one
    /// taken is kept until it is used.
    pub(crate) fetched: Vec<Fetched>,
    /// The device a person here is removing from the chat, until it
    /// is out: its commit is built again while it is still in.
    pub(crate) removing: Option<[u8; 32]>,
}

#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
pub(crate) struct Fetched {
    pub(crate) device: [u8; 32],
    pub(crate) key_package: Vec<u8>,
}

#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
pub(crate) struct JoinedBy {
    /// The welcome's order.
    pub(crate) order: u64,
    /// The device whose commit added this home: its history is taken
    /// from that device alone.
    pub(crate) added_by: [u8; 32],
    /// The chat history is still being gathered.
    pub(crate) gathering: bool,
}

#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
pub(crate) struct Unordered {
    pub(crate) ciphertext: Vec<u8>,
    /// The message as it is kept (`ChatMessage::to_bytes`): a device
    /// can't open its own ciphertext.
    pub(crate) message: Vec<u8>,
    /// The epoch it was sealed in: the chat relay orders it in that one
    /// alone, so once the chat is past it, it is sent again by its client
    /// or kept as not sent.
    pub(crate) epoch: u64,
    /// The client that sealed it: its to post, seal again or give up while
    /// it runs (`folder::clients`).
    pub(crate) by: ClientId,
    /// Whether it is posted as it is, or sealed again first.
    pub(crate) posting: Posting,
}

impl Unordered {
    /// The message as it was sealed in the chat `chat`, signed by this
    /// home: what is kept of it, since no device opens its own ciphertext.
    pub(crate) fn sealed_message(&self, chat: &[u8]) -> Result<ChatMessage, Failure> {
        ChatMessage::from_bytes(&ChatId::from_bytes(chat.to_vec()), &self.message)
            .map_err(|why| Failure::Chat(why.to_string()))
    }
}

/// How a message set aside is posted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Posting {
    /// As it was sealed: the chat relay may have taken it.
    AsSealed,
    /// The chat relay refused its first post as sealed for an epoch past
    /// (`StaleEpoch`), so it never took it: it is sealed again once this
    /// home's state reaches the epoch the relay said it was in then, the
    /// new seal set aside in its place in one write, by its client while
    /// that one runs, by any client of the home once it ended.
    SealAgain {
        /// The chat relay's epoch when it refused it.
        relay_epoch: u64,
    },
}

#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
pub(crate) struct WaitingChange {
    /// The epoch it was built for.
    pub(crate) epoch: u64,
    pub(crate) commit: Vec<u8>,
    pub(crate) welcome: Option<Vec<u8>>,
}

#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
pub(crate) struct Adding {
    pub(crate) device: [u8; 32],
    /// The one key package of its this home took: the chat relay gives
    /// each device one, so it is kept until the add is ordered.
    pub(crate) key_package: Vec<u8>,
    /// Once it is in the chat: the pieces of history sealed for it that
    /// aren't posted yet, the next first. Sealed once, so a pass cut off
    /// goes on with the same set.
    pub(crate) passing: Option<Vec<Vec<u8>>>,
    /// The order of this home's commit that added it, once taken: the
    /// history passed on is what was ordered before it.
    pub(crate) added_at: Option<u64>,
}

/// The chats' state files, as one step sees them. Clones share what is
/// staged.
#[derive(Clone)]
pub(crate) struct ChatStates {
    locked: Arc<Locked>,
    staged: Arc<Mutex<HashMap<Vec<u8>, Staged>>>,
}

struct Staged {
    state: ChatState,
    /// What the file carries that this release doesn't understand: none
    /// for a state not written yet.
    kept: Option<Kept<wire::ChatState>>,
    changed: bool,
}

/// The folder of every chat's own files.
pub(crate) const CHATS: &str = "chats";
/// A chat's state, in its folder.
pub(crate) const STATE_FILE: &str = "state";
/// A chat's pieces of history while this home gathers them, in its folder.
pub(crate) const PIECES: &str = "pieces";

/// The folder of the chat `id`.
pub(crate) fn chat_folder(id: &[u8]) -> PathBuf {
    PathBuf::from(CHATS).join(hex(id))
}

fn state_file(id: &[u8]) -> PathBuf {
    chat_folder(id).join(STATE_FILE)
}

impl ChatStates {
    pub(crate) fn new(locked: Arc<Locked>) -> ChatStates {
        ChatStates { locked, staged: Arc::default() }
    }

    /// What `read` makes of the chat `id`'s state; `None` when this home
    /// holds none.
    pub(crate) fn read<T>(&self, id: &[u8], read: impl FnOnce(&ChatState) -> T) -> Result<Option<T>, Failure> {
        self.stage(id)?;
        Ok(self.staged.lock().unwrap().get(id).map(|staged| read(&staged.state)))
    }

    /// Changes the chat `id`'s state, to be written at the next flush;
    /// `None` when this home holds none.
    pub(crate) fn change<T>(&self, id: &[u8], change: impl FnOnce(&mut ChatState) -> T) -> Result<Option<T>, Failure> {
        self.stage(id)?;
        let mut staged = self.staged.lock().unwrap();
        Ok(staged.get_mut(id).map(|staged| {
            staged.changed = true;
            change(&mut staged.state)
        }))
    }

    /// Writes every state changed since the last flush.
    pub(crate) fn flush(&self) -> Result<(), Failure> {
        for (id, staged) in self.staged.lock().unwrap().iter_mut().filter(|(_, staged)| staged.changed) {
            staged.kept = Some(CHAT_STATE.save(&self.locked, &state_file(id), &staged.state, staged.kept.as_ref())?);
            staged.changed = false;
        }
        Ok(())
    }

    /// Deletes the chat `id`'s state, at once: what a home removed from a
    /// chat must do before it can be let in again. One moved aside goes
    /// with it, holding as it does an epoch's secrets.
    pub(crate) fn delete(&self, id: &[u8]) -> Result<(), Failure> {
        self.staged.lock().unwrap().remove(id);
        self.locked.remove(&state_file(id))?;
        self.locked.remove_set_aside(&state_file(id))?;
        self.locked.remove(&chat_folder(id).join(PIECES))
    }

    /// Whether the chat `id`'s state is a later release's (a newer file
    /// major, or one needing a feature this release lacks), which this
    /// release leaves as it is.
    pub(crate) fn is_newer(&self, id: &[u8]) -> Result<bool, Failure> {
        if self.staged.lock().unwrap().contains_key(id) {
            return Ok(false);
        }
        Ok(CHAT_STATE.left_alone(&self.locked, &state_file(id))?.is_some())
    }

    /// Reads the chat `id`'s file, unless it is staged already.
    fn stage(&self, id: &[u8]) -> Result<(), Failure> {
        if self.staged.lock().unwrap().contains_key(id) {
            return Ok(());
        }
        match CHAT_STATE.open(&self.locked, &state_file(id))? {
            Opened::Missing => {}
            Opened::Loaded(Loaded { value, kept }) => {
                let staged = Staged { state: value, kept: Some(kept), changed: false };
                self.staged.lock().unwrap().insert(id.to_vec(), staged);
            }
            Opened::LeftAlone(why) => {
                return Err(Failure::Folder(format!(
                    "the state of chat {} was written by a later release ({why}): update yori to open it",
                    hex(id)
                )));
            }
            Opened::Damaged(why) => self.locked.set_aside(&state_file(id), &why)?,
        }
        Ok(())
    }
}

/// Why the MLS library's read or write of a chat's state failed.
#[derive(Debug)]
pub(crate) struct StateError(String);

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StateError {}

impl yori_chat::store::IntoAnyError for StateError {}

impl From<Failure> for StateError {
    fn from(failure: Failure) -> StateError {
        StateError(failure.to_string())
    }
}

impl GroupStateStorage for ChatStates {
    type Error = StateError;

    fn state(&self, group_id: &[u8]) -> Result<Option<Zeroizing<Vec<u8>>>, StateError> {
        Ok(self.read(group_id, |state| Zeroizing::new(state.group.clone()))?)
    }

    /// None is kept: [`ChatStates::write`] is never given one.
    fn epoch(&self, _group_id: &[u8], _epoch_id: u64) -> Result<Option<Zeroizing<Vec<u8>>>, StateError> {
        Ok(None)
    }

    /// A chat's state alone: the chat crate, the one owner of the rule,
    /// hands no store a past epoch's keys, so one here is that rule broken,
    /// never dropped quietly.
    fn write(
        &mut self,
        state: GroupState,
        inserts: Vec<EpochRecord>,
        updates: Vec<EpochRecord>,
    ) -> Result<(), StateError> {
        assert!(inserts.is_empty() && updates.is_empty(), "a chat's store was handed a past epoch's keys");
        self.stage(&state.id)?;
        let mut staged = self.staged.lock().unwrap();
        let entry =
            staged.entry(state.id).or_insert_with(|| Staged { state: ChatState::default(), kept: None, changed: true });
        entry.changed = true;
        let kept = &mut entry.state;
        kept.group = state.data.to_vec();
        Ok(())
    }

    /// None is kept: [`ChatStates::write`] is never given one.
    fn max_epoch_id(&self, _group_id: &[u8]) -> Result<Option<u64>, StateError> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::ChatStates;
    use crate::session_chat::folder::chat_folder::ChatFolder;
    use crate::session_chat::scratch::ScratchHome;
    use std::sync::Arc;
    use yori_chat::store::{EpochRecord, GroupState, GroupStateStorage};
    use zeroize::Zeroizing;

    #[test]
    #[should_panic(expected = "past epoch")]
    fn a_past_epoch_handed_to_the_store_breaks_the_chat_crates_rule_and_is_never_dropped_quietly() {
        let home = ScratchHome::new();
        let mut states = ChatStates::new(Arc::new(ChatFolder::open(&home.0).unwrap().lock().unwrap()));
        let state = GroupState { id: vec![1; 32], data: Zeroizing::new(vec![2]) };
        let _ = states.write(state, vec![EpochRecord::new(0, Zeroizing::new(vec![3]))], Vec::new());
    }
}
