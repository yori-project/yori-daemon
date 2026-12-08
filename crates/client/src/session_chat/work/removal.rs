//! An owner removes a device: at a person's word, this
//! home's commit takes a device out of the chat. The machine takes it from
//! an owner's device alone (any other removes only a device it asked out
//! or that has no role); the device keeps its role and waits to be let in
//! again, and every home taking the commit lets it in by its record no
//! more. The device being removed is kept in the chat's state, as an
//! add's is, so a commit that lost its epoch to another's is built again
//! while the device is still in.

use super::step::{Held, Step};
use crate::chat::{DeviceKey, Post};
use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat::chat_home::{chat_failed, device_key};
use crate::session_chat::outcomes::NotRemoved;
use crate::session_chat::work::change::Due;
use yori_chat::Change;

impl Step<'_> {
    /// Begins removing `device` from the chat: the commit to post, or why
    /// not.
    pub(crate) fn begin_remove(&self, device: DeviceKey) -> Result<Result<Post, NotRemoved>, Failure> {
        let Some(mut held) = self.held()? else { return Ok(Err(NotRemoved::NotInChat)) };
        // No commit removes its own committer.
        if device == self.me() {
            return Ok(Err(NotRemoved::Yourself));
        }
        if !in_chat(&held, &device)? {
            return Ok(Err(NotRemoved::NotInChat));
        }
        if self.is_busy(&held)? {
            return Ok(Err(NotRemoved::Busy));
        }
        self.stop_gathering(&held)?;
        let change = match removal(&mut held, device)? {
            Ok(change) => change,
            Err(not_removed) => return Ok(Err(not_removed)),
        };
        self.change(&held.id, |state| state.removing = Some(device))?;
        self.keep_waiting(&held, change).map(Ok)
    }

    /// The device being removed, removed again while it is still in the
    /// chat (its commit lost its epoch to another's); forgotten once it is
    /// out. Nothing is due for it while a change waits to be committed.
    pub(super) fn go_on_removing(&self, held: &mut Held, device: DeviceKey) -> Result<Option<Due>, Failure> {
        if in_chat(held, &device)? {
            let Ok(change) = removal(held, device)? else { return Ok(None) };
            return self.keep_waiting(held, change).map(|post| Some(Due::Post(post)));
        }
        self.change(&held.id, |state| state.removing = None)?;
        self.flush()?;
        Ok(None)
    }
}

/// The commit that removes `device`; busy while a change waits to be
/// committed.
fn removal(held: &mut Held, device: DeviceKey) -> Result<Result<Change, NotRemoved>, Failure> {
    match held.chat.remove(&device_key(device)?) {
        Ok(change) => Ok(Ok(change)),
        Err(yori_chat::Error::CommitRequired | yori_chat::Error::CommitWaiting) => Ok(Err(NotRemoved::Busy)),
        Err(other) => Err(chat_failed(other)),
    }
}

fn in_chat(held: &Held, device: &DeviceKey) -> Result<bool, Failure> {
    let devices = held.chat.devices().map_err(chat_failed)?;
    Ok(devices.iter().any(|in_it| in_it.device().as_bytes() == device))
}
