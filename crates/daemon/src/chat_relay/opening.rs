//! A session's chat opened: only an owner's device opens
//! one, with the public state of a chat it made whose id begins with the
//! session's `next`, 16 random bytes this machine chooses in memory and
//! never keeps, a new one after every end. The opening device draws the
//! id's other 16 bytes itself, so no machine can make an honest device
//! open a chat under an id used before ([`yori_proto::chat_id`]). The chat
//! is made whole out of place and renamed into it: in memory only once it
//! is in place, else `NotKept`, its `next` kept so the same open may be
//! asked again.

use super::session_chat::{Carried, SessionChat};
use super::store::Store;
use super::store::switch::Switched;
use super::{Answer, ChatRelays, Inner, SessionNow, store};
use crate::log::{Log, log};
use anyhow::{Result, anyhow};
use yori_proto::chat_id::{NEXT_LEN, Next, opens_next};
use yori_proto::{ChatDevice, ChatRefusal};

impl ChatRelays {
    /// `device` opens `session`'s chat with the public state of one it made.
    pub fn open(&self, session: u64, device: ChatDevice, public_state: &[u8]) -> Answer<()> {
        self.with_inner(|inner, log| inner.open(session, device, public_state, log))
    }
}

impl Inner {
    /// `session`'s next, chosen now from the system's random source if it
    /// has none.
    pub(super) fn next_of(&mut self, session: u64) -> Result<Next> {
        if let Some(next) = self.next.get(&session) {
            return Ok(*next);
        }
        let mut next = [0; NEXT_LEN];
        getrandom::fill(&mut next).map_err(|e| anyhow!("the OS gave no random numbers for a chat's id: {e}"))?;
        self.next.insert(session, next);
        Ok(next)
    }

    fn open(&mut self, session: u64, device: ChatDevice, public_state: &[u8], log: &Log) -> Answer<()> {
        // One that ended as it was asked is given no chat (its end
        // forgot what it had).
        let now = (self.session_now)(session);
        if now == SessionNow::Ended {
            return Ok(Err(ChatRefusal::NoSession));
        }
        let roles = match self.ready_to_change(session, now, log)? {
            Ok(roles) => roles,
            Err(refusal) => return Ok(Err(refusal)),
        };
        if self.chats.contains_key(&session) {
            return Ok(Err(ChatRefusal::AlreadyOpen));
        }
        // A chat starts with someone who can let others in: an owner's device.
        if !roles.owns_the_machine(&device) {
            return Ok(Err(ChatRefusal::OwnersOnly));
        }
        // Chosen now if the session has none, so an id from before a
        // restart never matches.
        let next = self.next_of(session)?;
        let chat = match SessionChat::open(self.relaying()?, public_state, device) {
            Ok(chat) => chat,
            Err(refusal) => return Ok(Err(refusal)),
        };
        if !opens_next(&chat.id(), &next) {
            return Ok(Err(ChatRefusal::NotNext));
        }
        Ok(self.opened(session, chat, log))
    }

    /// `chat` is opened as `session`'s: any files in its place no chat in
    /// memory stands for moved aside first, then it is made whole out of
    /// place and renamed into it. In memory, its `next` forgotten, only
    /// once it is in place; else `NotKept`.
    fn opened(&mut self, session: u64, mut chat: SessionChat, log: &Log) -> Result<(), ChatRefusal> {
        let written = match &self.store {
            Some(store) => clear_place(store, session, log).and_then(|()| open_files(store, session, &chat)).map(Some),
            None => Ok(None),
        };
        match written {
            Ok(written) => {
                let switched = written.map(|(switched, carried)| {
                    chat.wrote(carried);
                    switched
                });
                self.unsynced(session, switched, log);
                self.chats.insert(session, chat);
                self.next.remove(&session);
                self.wrote(session);
                Ok(())
            }
            Err(why) => Err(self.refused_not_kept(session, &why, log)),
        }
    }
}

/// Never a chat opened over files in `session`'s place: any there (one an
/// end, a key change or a session's end couldn't rename out) are moved
/// aside first, said in the log.
fn clear_place(store: &Store, session: u64, log: &Log) -> Result<()> {
    if !store.holds_chat(session) {
        return Ok(());
    }
    let aside = store.set_aside(session)?;
    log!(
        log,
        "yori: files of a chat of session #{session:016x} no chat here stands for were in its place: moved aside ({}) before a chat is opened",
        aside.display()
    );
    Ok(())
}

/// A new chat's files, `session`'s from the rename on, and what they
/// carry.
fn open_files(store: &Store, session: u64, chat: &SessionChat) -> Result<(Switched, Carried)> {
    let hot = store::encode_hot(&chat.hot_file(), chat.carried().hot.as_ref())?;
    let cold = store::encode_cold(&chat.cold_file(), chat.carried().cold.as_ref())?;
    let switched = store.open(session, &cold.bytes, &hot.bytes)?;
    Ok((switched, Carried { hot: Some(hot.kept), cold: Some(cold.kept) }))
}
