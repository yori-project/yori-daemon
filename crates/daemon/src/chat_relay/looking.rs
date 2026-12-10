//! A session's chat as a device's watch sees it: open,
//! none (with the `next` the id to open begins with), or waiting on this machine, told as a
//! status (`ChatNow::Waits`), never refused in words: a chat kept that
//! can't be had back now (its files can't be read, a later release kept
//! it), its session may be there though this daemon doesn't hold it,
//! who has a role can't be read, or this machine's relay keys can't
//! be loaded (it relays no chat). A chat left alone is read again
//! at each look; nothing else is written by one.

use super::session_chat::{Keys, Roles};
use super::{Answer, ChatRelays, Inner, Look, SessionNow};
use crate::log::Log;
use anyhow::Result;
use bytes::Bytes;
use std::sync::Arc;
use yori_proto::{ChatDevice, ChatItem, ChatNow, ChatRefusal, ChatStatus, WhyWaits};

impl ChatRelays {
    /// `session`'s chat for `device`, and what its watch hasn't sent of
    /// what it is owed after `after`; `None` once the session ended,
    /// nothing of it made again (its `next`).
    pub fn look(&self, session: u64, device: &ChatDevice, after: u64) -> Result<Option<Look>> {
        self.with_inner(|inner, log| match (inner.session_now)(session) {
            SessionNow::Ended => Ok(None),
            now => inner.look((session, now), device, after, log).map(Some),
        })
    }
}

impl Inner {
    fn look(&mut self, (session, now): (u64, SessionNow), device: &ChatDevice, after: u64, log: &Log) -> Result<Look> {
        let (roles, keys) = match self.ready(session, now, log) {
            Ok(ready) => ready,
            Err(why) => return Ok(self.waiting(session, why)),
        };
        self.waiting_since.remove(&session);
        let relay = Bytes::copy_from_slice(&keys.identity.to_bytes());
        let Some(chat) = self.chats.get(&session) else {
            let chat = ChatNow::None { relay, next: self.next_of(session)? };
            return Ok(Look { status: ChatStatus { chat }, items: Vec::new(), held: 0 });
        };
        let status = ChatStatus { chat: ChatNow::Open { relay, info: chat.info(device, &roles) } };
        let (owed, held) = chat.owed(device, after, self.bounds.window);
        let items = owed.into_iter().map(|held| ChatItem { order: held.order, at: held.at, what: held.what }).collect();
        Ok(Look { status, items, held })
    }

    /// A status saying `session`'s chat waits on this machine, for `why`,
    /// with how long it has, as this daemon first found it so for `why`.
    fn waiting(&mut self, session: u64, why: WhyWaits) -> Look {
        let now = self.clock.now().unix_millis();
        let since = match self.waiting_since.get(&session) {
            Some((was, since)) if *was == why => *since,
            _ => now,
        };
        self.waiting_since.insert(session, (why, since));
        let chat = ChatNow::Waits { why, waited: now.saturating_sub(since) };
        Look { status: ChatStatus { chat }, items: Vec::new(), held: 0 }
    }

    /// Who has a role in `session`, and the relay keys, once nothing makes
    /// its chat wait (the session, `now`, among it): a chat left alone is
    /// read again first, unless sealed. Without relay keys this machine
    /// relays no chat: one kept is left alone for them, and none can be
    /// opened.
    pub(super) fn ready(&mut self, session: u64, now: SessionNow, log: &Log) -> Result<(Roles, Arc<Keys>), WhyWaits> {
        if let SessionNow::MayBeThere(why) = now {
            return Err(why);
        }
        let roles = (self.roles)(session).ok_or(WhyWaits::Roles)?;
        if self.too_new.contains_key(&session) {
            return Err(WhyWaits::NewerBuild);
        }
        self.read_again(session, log);
        match self.left_alone.get(&session) {
            Some(why) => Err(*why),
            None if self.too_new.contains_key(&session) => Err(WhyWaits::NewerBuild),
            None => Ok((roles, self.keys.clone().map_err(|_| WhyWaits::RelayKeys)?)),
        }
    }

    /// [`Inner::ready`] for a request that would change the chat: refused
    /// `Restarting` while sealed, and `Waits` while it waits.
    pub(super) fn ready_to_change(&mut self, session: u64, now: SessionNow, log: &Log) -> Answer<Roles> {
        if self.sealed {
            return Ok(Err(ChatRefusal::Restarting));
        }
        Ok(self.ready(session, now, log).map(|(roles, _)| roles).map_err(|why| ChatRefusal::Waits { why }))
    }
}
