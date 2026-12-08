//! What becomes of the chats a machine relays as the machine changes: a
//! session ends, the sessions that live are known again, it is given a
//! new device key, a handover takes its files or gives them back.

use super::store::Store;
use super::{ChatRelays, Inner, relay_key};
use crate::log::{Log, log};
use std::collections::BTreeSet;
use yori_chat::RelayKey;
use yori_net::DeviceKey;

impl Inner {
    /// The key change is the record: each chat leaves memory at once, and
    /// a folder its rename left in place fails the identity check at
    /// start, or is moved aside by the next open, never had back.
    fn forget_every_chat(&mut self, log: &Log) {
        let sessions: Vec<u64> = self.chats.keys().copied().collect();
        for session in sessions {
            log!(log, "yori: the chat of session #{session:016x} named this machine's old key: it is deleted");
            self.chats.remove(&session);
            self.next.remove(&session);
            if let Some(Err(why)) = self.store.as_ref().map(|store| store.delete_chat(session)) {
                log!(
                    log,
                    "yori: the chat of session #{session:016x} couldn't be deleted ({why:#}): it is moved aside at the next start"
                );
            }
        }
    }
}

impl ChatRelays {
    /// `session` ended: its chat goes, with everything held, and its
    /// watches end `SessionEnded`. While sealed nothing is written (the
    /// next daemon deletes the folder, its session not live), but the
    /// watches are told all the same. What it held is room for the
    /// sessions refused `MachineFull`, which are told so.
    pub fn session_ended(&self, session: u64) {
        self.with_inner(|inner, log| {
            if !inner.sealed {
                inner.forget(session, log);
            }
        });
        self.woke(session);
        self.wakes.lock().unwrap().remove(&session);
    }

    /// The chats of sessions not among `live` go: each ended while no
    /// daemon ran, or while this one could change nothing.
    pub fn settle(&self, live: &BTreeSet<u64>) {
        let gone = self.with_inner(|inner, log| {
            let stored = inner.store.iter().flat_map(Store::sessions);
            let kept: BTreeSet<u64> = stored.chain(inner.chats.keys().copied()).collect();
            let gone: Vec<u64> = kept.difference(live).copied().collect();
            for session in &gone {
                inner.forget(*session, log);
            }
            gone
        });
        gone.into_iter().for_each(|session| self.woke(session));
    }

    /// This machine has a new device key: its relay is someone else to
    /// every chat it relayed, so they go, and chats are opened anew.
    /// Blocks on the disk.
    pub fn rebound(&self, device_key: &DeviceKey) {
        // Handed over, the files are the next daemon's: nothing is written
        // (one that carries on asks again as it does). The key it has
        // already changes nothing.
        let rebound = self.with_inner(|inner, log| {
            let Ok(keys) = &inner.keys else { return false };
            if inner.sealed || keys.identity.device() == &device_key.public() {
                return false;
            }
            let rebound = RelayKey::from_secret(&keys.key.secret()).map(|key| relay_key::bound(key, device_key));
            inner.keys = rebound.map_err(|e| e.to_string());
            inner.forget_every_chat(log);
            true
        });
        if !rebound {
            return;
        }
        // Every watch: one on this machine's socket watched as the old key.
        let watched: Vec<u64> = self.wakes.lock().unwrap().keys().copied().collect();
        watched.into_iter().for_each(|session| self.woke(session));
    }

    /// From now on nothing is changed or written: a handover took the
    /// files, or the daemon stops writing. Waits for a change under way.
    pub fn seal(&self) {
        self.inner.lock().unwrap().sealed = true;
    }

    /// The handover failed: chats are relayed again. What changed
    /// meanwhile is the caller's to say again ([`ChatRelays::tend`],
    /// [`ChatRelays::settle`]).
    pub fn unseal(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.sealed = false;
        // The relay's own tries waited while it was sealed.
        inner.retry_news.notify_one();
        drop(inner);
        // A connection kept across the handover may hold requests refused
        // `Restarting` that nothing else would prompt again.
        for wake in self.wakes.lock().unwrap().values() {
            wake.send_modify(|woken| woken.unsealed += 1);
        }
    }
}
