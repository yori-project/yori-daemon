//! Changing who is in the chat: what a home in the chat
//! owes it now. A commit this home built is posted until the chat relay
//! orders one for its epoch; a device this home let in and that waits is
//! added, for exactly its key, with the one key package taken for it; a
//! device it added is passed the chat history; a removal the chat relay
//! asked for is committed, by whichever client is there first.
//!
//! The commit, the device being added, the history sealed for it and the
//! key packages taken are in the chat's state, so a client that stopped,
//! or another client of the home, goes on from where it was: the same
//! bytes are posted again, never a second commit for one epoch, and a key
//! package the chat relay gave (one of each device, to each device) is
//! never lost.

use super::say::InFlight;
use super::step::{Held, Step};
use crate::chat::{DeviceKey, Info, Post};
use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat::chat_home::{chat_failed, device_key};
use crate::session_chat::folder::chat::chat_state::{Adding, ChatState, Fetched, WaitingChange};
use crate::session_chat::folder::sessions::let_in;
use crate::session_chat::outcomes::NotAdded;
use yori_chat::Change;

/// What this home owes the chat now.
#[derive(Debug)]
pub(crate) enum Due {
    Nothing,
    /// Post this change, built for the chat's epoch now.
    Post(Post),
    /// Take a key package of this waiting device from the machine, and
    /// add it.
    Fetch(DeviceKey),
    /// Pass these pieces of the chat history to the device just added.
    Pass {
        to: DeviceKey,
        pieces: Vec<Vec<u8>>,
    },
    /// The device this home was adding is given up: it no longer waits
    /// and isn't in the chat, or its add couldn't be built again.
    GaveUp(DeviceKey),
    /// Post these messages, sealed again for clients of the home that
    /// ended ([`super::seal_again`]).
    SealedAgain(Vec<InFlight>),
}

impl Step<'_> {
    /// What is due in the chat as the machine told it. `skip` are
    /// waiting devices not to add now: no key package could be had.
    pub(crate) fn due(&self, info: &Info, skip: &[DeviceKey]) -> Result<Due, Failure> {
        let Some(mut held) = self.held()? else { return Ok(Due::Nothing) };
        let state = self.state_of(&held.id)?;
        if let Some(change) = state.change.filter(|change| change.epoch == held.chat.epoch()) {
            return Ok(Due::Post(post_of(&change)));
        }
        if let Some(adding) = state.adding {
            return self.go_on_adding(&mut held, info, adding);
        }
        if state.asked {
            self.stop_gathering(&held)?;
            let change = held.chat.commit().map_err(chat_failed)?;
            return self.wait_for(&held, change);
        }
        if let Some(device) = state.removing
            && let Some(due) = self.go_on_removing(&mut held, device)?
        {
            return Ok(due);
        }
        let sealed_again = self.seal_again_left(&mut held)?;
        if !sealed_again.is_empty() {
            return Ok(Due::SealedAgain(sealed_again));
        }
        self.let_in_due(&mut held, info, skip)
    }

    /// The first waiting device a client of this home let in, added. One
    /// whose key package isn't its is waited on no more: the package is
    /// forgotten, and it waits for another.
    fn let_in_due(&self, held: &mut Held, info: &Info, skip: &[DeviceKey]) -> Result<Due, Failure> {
        let waiting: Vec<DeviceKey> = info.waiting.iter().filter(|device| !skip.contains(device)).copied().collect();
        match let_in::first_let_in(&self.locked, &self.place.machine, &self.place.session, &waiting)? {
            Some(device) => Ok(self.add_with(held, device)?.unwrap_or(Due::Nothing)),
            None => Ok(Due::Nothing),
        }
    }

    /// The device being added: passed the history once it is in the
    /// chat, added again (its commit lost its epoch to another's) while
    /// it waits, and forgotten when it is neither or can't be added.
    fn go_on_adding(&self, held: &mut Held, info: &Info, adding: Adding) -> Result<Due, Failure> {
        let in_chat = held.chat.devices().map_err(chat_failed)?;
        if in_chat.iter().any(|device| *device.device().as_bytes() == adding.device) {
            return self.passing(held, adding);
        }
        if info.waiting.contains(&adding.device)
            && let Ok(change) = self.add(held, &adding)?
        {
            return self.wait_for(held, change);
        }
        self.change(&held.id, |state| state.adding = None)?;
        self.flush()?;
        Ok(Due::GaveUp(adding.device))
    }

    /// The pieces of history for the device just added: sealed once and
    /// kept, so a pass cut off goes on with the same set.
    fn passing(&self, held: &Held, adding: Adding) -> Result<Due, Failure> {
        let pieces = match (adding.passing, adding.added_at) {
            (Some(pieces), _) => pieces,
            (None, None) => return Err(Failure::Chat("a device was added by a commit this home never took".into())),
            (None, Some(added_at)) => {
                let pieces = self.seal_history(held, &adding.device, added_at)?;
                let kept = pieces.clone();
                self.change(&held.id, |state| {
                    if let Some(adding) = &mut state.adding {
                        adding.passing = Some(kept);
                    }
                })?;
                self.flush()?;
                pieces
            }
        };
        Ok(Due::Pass { to: adding.device, pieces })
    }

    /// Begins adding `device`, a waiting device: with `key_package`, one
    /// the machine just gave for it (kept at once, whatever comes of the
    /// add), or one taken before. The commit to post, the key package to
    /// fetch first, or why not.
    pub(crate) fn begin_add(
        &self,
        device: DeviceKey,
        key_package: Option<Vec<u8>>,
    ) -> Result<Result<Due, NotAdded>, Failure> {
        let Some(mut held) = self.held()? else { return Ok(Err(NotAdded::NotInChat)) };
        if let Some(key_package) = key_package {
            self.change(&held.id, |state| {
                state.fetched.retain(|fetched| fetched.device != device);
                state.fetched.push(Fetched { device, key_package });
            })?;
            self.flush()?;
        }
        if self.is_busy(&held)? {
            return Ok(Err(NotAdded::Busy));
        }
        self.add_with(&mut held, device)
    }

    /// Adds `device` with the key package kept for it: the commit to post,
    /// or [`Due::Fetch`] when none is kept. A key package refused is
    /// forgotten.
    fn add_with(&self, held: &mut Held, device: DeviceKey) -> Result<Result<Due, NotAdded>, Failure> {
        let fetched = self.state_of(&held.id)?.fetched.into_iter().find(|fetched| fetched.device == device);
        let Some(Fetched { key_package, .. }) = fetched else { return Ok(Ok(Due::Fetch(device))) };
        self.stop_gathering(held)?;
        let adding = Adding { device, key_package, passing: None, added_at: None };
        let added = self.add(held, &adding)?;
        self.change(&held.id, |state| state.fetched.retain(|fetched| fetched.device != device))?;
        let change = match added {
            Ok(change) => change,
            Err(why) => {
                self.flush()?;
                return Ok(Err(why));
            }
        };
        self.change(&held.id, |state| state.adding = Some(adding))?;
        self.wait_for(held, change).map(Ok)
    }

    fn add(&self, held: &mut Held, adding: &Adding) -> Result<Result<Change, NotAdded>, Failure> {
        match held.chat.add(&adding.key_package, &device_key(adding.device)?) {
            Ok(change) => Ok(Ok(change)),
            Err(yori_chat::Error::Refused(why)) => Ok(Err(NotAdded::KeyPackage(why.to_string()))),
            Err(yori_chat::Error::CommitWaiting) => Ok(Err(NotAdded::Busy)),
            Err(other) => Err(chat_failed(other)),
        }
    }

    /// Whether this home is changing who is in the chat already: adding
    /// or removing a device, or committing a change of this epoch.
    pub(super) fn is_busy(&self, held: &Held) -> Result<bool, Failure> {
        let (state, epoch) = (self.state_of(&held.id)?, held.chat.epoch());
        let committing = state.change.as_ref().is_some_and(|change| change.epoch == epoch);
        Ok(state.adding.is_some() || state.removing.is_some() || committing)
    }

    /// Keeps the commit just built until one is ordered for its epoch.
    fn wait_for(&self, held: &Held, change: Change) -> Result<Due, Failure> {
        self.keep_waiting(held, change).map(Due::Post)
    }

    /// Keeps the commit just built until one is ordered for its epoch:
    /// what to post.
    pub(super) fn keep_waiting(&self, held: &Held, change: Change) -> Result<Post, Failure> {
        let waiting = WaitingChange { epoch: held.chat.epoch(), commit: change.commit, welcome: change.welcome };
        let post = post_of(&waiting);
        self.change(&held.id, |state| state.change = Some(waiting))?;
        self.flush()?;
        Ok(post)
    }

    /// The chat relay refused this home's commit for good: it is given
    /// up, with the add, the removal or the request it carried.
    pub(crate) fn withdraw(&self) -> Result<(), Failure> {
        let Some(mut held) = self.held()? else { return Ok(()) };
        held.chat.withdraw().map_err(chat_failed)?;
        self.change(&held.id, |state| {
            state.change = None;
            state.adding = None;
            state.removing = None;
            state.asked = false;
        })?;
        self.flush()
    }

    /// The first `posted` pieces of history for the device this home
    /// added are passed: once every one is, it is added and passed.
    pub(crate) fn passed(&self, posted: usize) -> Result<bool, Failure> {
        let Some(held) = self.held()? else { return Ok(false) };
        let done = self.change(&held.id, |state| {
            let done = state.adding.as_mut().and_then(|adding| adding.passing.as_mut()).map(|pieces| {
                pieces.drain(..posted.min(pieces.len()));
                pieces.is_empty()
            });
            if done == Some(true) {
                state.adding = None;
            }
            done == Some(true)
        })?;
        self.flush()?;
        Ok(done)
    }

    /// Whether this home is adding `device`: committing its add, or
    /// passing it the chat.
    pub(crate) fn is_adding(&self, device: &DeviceKey) -> Result<bool, Failure> {
        let Some(held) = self.held()? else { return Ok(false) };
        Ok(self.state_of(&held.id)?.adding.is_some_and(|adding| adding.device == *device))
    }

    /// The device this home was adding isn't to be passed more: it left,
    /// or the machine refuses what is sealed for it.
    pub(crate) fn stop_adding(&self) -> Result<(), Failure> {
        let Some(held) = self.held()? else { return Ok(()) };
        self.change(&held.id, |state| state.adding = None)?;
        self.flush()
    }

    /// The state of the chat `id`, which this home holds.
    fn state_of(&self, id: &[u8]) -> Result<ChatState, Failure> {
        self.states
            .read(id, ChatState::clone)?
            .ok_or_else(|| Failure::Folder("a chat's state went while it was worked on".into()))
    }
}

fn post_of(change: &WaitingChange) -> Post {
    match &change.welcome {
        Some(welcome) => Post::Add { commit: change.commit.clone(), welcome: welcome.clone() },
        None => Post::ToChat(change.commit.clone()),
    }
}
