//! Changing a chat: a change is
//! built on a copy of the chat, written as [`super::store::switch`] says,
//! and the copy takes the chat's place in memory only once the switch's
//! rename is done. Done means done for the rest of this boot; a change
//! whose switch isn't done is `NotKept`, and didn't happen: memory is as
//! before, nothing is read back, and the session's watches are told
//! `ChatAgain(Kept)` once a write of it succeeds ([`super::retrying`]).
//! A request tends and writes only its own chat: no chat lets go of
//! anything for another's post ([`super::machine_room`]).

use super::machine_room::Room;
use super::session_chat::{Carried, Changed, Followed, Roles, SessionChat};
use super::store::switch::{Change, Switched};
use super::store::{self, Encoded, Store};
use super::{Answer, ChatRelays, Inner};
use crate::file_body::say_replaced;
use crate::log::{Log, log};
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};
use yori_proto::ChatRefusal;
use yori_proto::keeping::NotUnderstood;

impl ChatRelays {
    /// Change `session`'s chat, by who has a role in it now: on a copy,
    /// kept only once written, its watches told only if something changed.
    pub(super) fn change<T>(
        &self,
        session: u64,
        change: impl FnOnce(&mut SessionChat, &Roles) -> Result<T, ChatRefusal>,
    ) -> Answer<T> {
        self.change_in_room(session, |chat, roles, _| change(chat, roles))
    }

    /// As [`ChatRelays::change`], by the room the machine's other chats
    /// leave this one too: refused `MachineFull`, its watches are
    /// told once there is room.
    pub(super) fn change_in_room<T>(
        &self,
        session: u64,
        change: impl FnOnce(&mut SessionChat, &Roles, Room) -> Result<T, ChatRefusal>,
    ) -> Answer<T> {
        self.with_inner(|inner, log| {
            let now = (inner.session_now)(session);
            let roles = match inner.ready_to_change(session, now, log)? {
                Ok(roles) => roles,
                Err(refusal) => return Ok(Err(refusal)),
            };
            let room = inner.room_for(session);
            let Some(chat) = inner.chats.get(&session) else { return Ok(Err(ChatRefusal::NoChat)) };
            let mut copy = chat.clone();
            let answer = match change(&mut copy, &roles, room) {
                Ok(answer) => answer,
                Err(refusal @ ChatRefusal::MachineFull { .. }) => {
                    inner.wants_room(session);
                    return Ok(Err(refusal));
                }
                Err(refusal) => return Ok(Err(refusal)),
            };
            Ok(inner.apply(session, copy, &roles, log).map(|()| answer))
        })
    }

    /// Put every chat in order: by who has a role now (it may have
    /// changed), and by what was held as long as it may be, ending each
    /// no owner's device follows (an end that couldn't be recorded is
    /// tried again so); read again each chat left alone; and try a write
    /// of every session refused `NotKept`. Nothing while sealed.
    pub fn tend(&self) {
        self.with_inner(|inner, log| {
            if inner.sealed {
                return;
            }
            let left_alone: Vec<u64> = inner.left_alone.keys().copied().collect();
            left_alone.into_iter().for_each(|session| inner.read_again(session, log));
            let all = inner.chats.keys().copied().collect();
            inner.tend_chats(all, log);
            let refused: Vec<u64> = inner.refused_since.keys().copied().collect();
            inner.try_writes(refused, std::time::Instant::now(), log);
        });
    }
}

impl Inner {
    /// The change built on `copy`, a copy of `session`'s chat, tended and
    /// written. `NotKept` when it wasn't written: memory is as before.
    fn apply(&mut self, session: u64, mut copy: SessionChat, roles: &Roles, log: &Log) -> Result<(), ChatRefusal> {
        let followed = copy.tend(Some(roles));
        if let Err(why) = self.put(session, copy, log) {
            return Err(self.refused_not_kept(session, &why, log));
        }
        if followed == Followed::ByNobody {
            self.end_unfollowed(session, roles, log);
        }
        Ok(())
    }

    /// The chats of `sessions` tended on a copy, by who has a role now and
    /// their bounds; each written that changed. One no owner's device in it can follow any more ends, so
    /// that a chat can be opened afresh.
    pub(super) fn tend_chats(&mut self, sessions: Vec<u64>, log: &Log) {
        let mut copies = BTreeMap::new();
        let mut unfollowed = Vec::new();
        for session in &sessions {
            let Some(chat) = self.chats.get(session) else { continue };
            let mut copy = chat.clone();
            let roles = (self.roles)(*session);
            // Nobody follows only by roles known (`tend`).
            if copy.tend(roles.as_ref()) == Followed::ByNobody
                && let Some(roles) = roles
            {
                unfollowed.push((*session, roles));
            }
            copies.insert(*session, copy);
        }
        let unwritten = self.put_tended(copies, log);
        // A chat whose tend wasn't written is as it was: it ends, if it
        // still must, at the tend that is.
        for (session, roles) in unfollowed.into_iter().filter(|(session, _)| !unwritten.contains(session)) {
            self.end_unfollowed(session, &roles, log);
        }
    }

    /// Write each of `copies`, tended chats nobody asked to change: one
    /// that can't be written changes nothing, is said, and is tended
    /// again next time. The sessions not written.
    fn put_tended(&mut self, copies: BTreeMap<u64, SessionChat>, log: &Log) -> BTreeSet<u64> {
        let mut unwritten = BTreeSet::new();
        for (session, copy) in copies {
            if let Err(why) = self.put(session, copy, log) {
                log!(
                    log,
                    "yori: the chat of session #{session:016x} couldn't be put in order ({why:#}): it is as it was, and tried again at the next tend"
                );
                unwritten.insert(session);
            }
        }
        unwritten
    }

    /// `chat` as `session`'s, written if anything of it changed: in memory
    /// once its switch is done; `Err` with memory as before when it isn't.
    pub(super) fn put(&mut self, session: u64, mut chat: SessionChat, log: &Log) -> Result<()> {
        let changed = chat.take_changed();
        let unsaved = &changed.unsaved;
        let nothing_new =
            changed.cold.is_none() && unsaved.held.is_empty() && unsaved.dropped.is_empty() && !changed.converts;
        if nothing_new && self.chats.get(&session).is_some_and(|kept| kept.hot_file() == chat.hot_file()) {
            return Ok(());
        }
        let switched = match &self.store {
            Some(store) => {
                let Written { switched, carried, replaced } = write_change(store, session, &chat, &changed)?;
                chat.wrote(carried);
                say_replaced(log, &format!("the chat of session #{session:016x}"), &replaced);
                Some(switched)
            }
            None => None,
        };
        for said in &changed.unsaved.said {
            log!(log, "yori: the chat of session #{session:016x}: {said}");
        }
        self.unsynced(session, switched, log);
        self.chats.insert(session, chat);
        self.wrote(session);
        Ok(())
    }

    /// A write of `session`'s chat is done: its watches look again, and
    /// are told they may ask again what was refused `NotKept`.
    pub(super) fn wrote(&mut self, session: u64) {
        self.untold.changed.push(session);
        self.kept(session);
    }

    /// Say a change whose switch is done but whose last sync failed: it
    /// stands in this boot, and nothing makes it lasting.
    pub(super) fn unsynced(&self, session: u64, switched: Option<Switched>, log: &Log) {
        if let Some(Switched::Unsynced(why)) = switched {
            log!(
                log,
                "yori: a change to the chat of session #{session:016x} is made, and the disk couldn't be made to keep it ({why:#}): a power loss may undo it"
            );
        }
    }

    /// `session`'s chat couldn't be written, as `why` says: refused
    /// `NotKept`, said, and tried again by the relay.
    pub(super) fn refused_not_kept(&mut self, session: u64, why: &anyhow::Error, log: &Log) -> ChatRefusal {
        log!(log, "yori: the chat of session #{session:016x} couldn't be written ({why:#}): not kept, and as it was");
        self.not_kept(session);
        ChatRefusal::NotKept
    }

    /// `session`'s chat, which no owner's device in it can follow any
    /// more, ends, said with why: it can let nobody in.
    fn end_unfollowed(&mut self, session: u64, roles: &Roles, log: &Log) {
        let Some(why) = self.chats.get(&session).map(|chat| chat.why_unfollowed(roles)) else { return };
        let why = format!(
            "no owner's device in it can follow it any more ({why}): it can let nobody in, and is deleted, to be opened afresh"
        );
        self.end_chat(session, &why, log);
    }
}

/// A change written to a chat's files.
struct Written {
    switched: Switched,
    /// What its files carry now.
    carried: Carried,
    /// Each item kept whole that one of this release's at its key
    /// replaced.
    replaced: Vec<NotUnderstood>,
}

/// The change `changed` says of `chat`, written to `session`'s files.
fn write_change(store: &Store, session: u64, chat: &SessionChat, changed: &Changed) -> Result<Written> {
    let carried = chat.carried();
    let hot = store::encode_hot(&chat.hot_file(), carried.hot.as_ref())?;
    let mut replaced = hot.replaced;
    let (cold, cold_kept) = match changed.cold {
        Some((generation, _)) => {
            let Encoded { bytes, kept, replaced: in_cold } =
                store::encode_cold(&chat.cold_file(), carried.cold.as_ref())?;
            replaced.extend(in_cold);
            (Some((generation, bytes)), Some(kept))
        }
        None => (None, carried.cold.clone()),
    };
    let superseded = store::switch::Superseded {
        cold: changed.cold.map(|(_, superseded)| superseded),
        items: changed.unsaved.dropped.clone(),
    };
    let held = |orders: &[u64]| orders.iter().filter_map(|order| chat.item(*order)).collect();
    let change = Change {
        items: held(&changed.unsaved.held),
        converted: held(&changed.converted),
        cold,
        hot: hot.bytes,
        superseded,
    };
    let switched = store.switch(session, change)?;
    Ok(Written { switched, carried: Carried { hot: Some(hot.kept), cold: cold_kept }, replaced })
}
