//! Reading back the chats a machine relays: when the
//! daemon starts, and when a chat left alone is read again (at each ask
//! and tending). A chat whose files can't be read now (an I/O error), or
//! whose machine relays no chat now, is left alone and waits; a newer
//! build's is left alone too; only one whose files read whole and don't
//! decode, or that a power loss could not have left, is moved aside.
//! Nothing that was written is ever read back to undo a change: a change
//! is in memory only once written ([`super::changing`]).

use super::Inner;
use super::session_chat::{ReadBack, SessionChat};
use super::store::Kept;
use crate::log::{Log, log};
use yori_proto::WhyWaits;

impl Inner {
    /// Read every chat kept: one that can't be had back is moved aside
    /// (its files don't decode, or it names a relay identity that isn't
    /// this machine's), one left alone waits, a newer build's is left
    /// alone, each said in the log.
    pub(super) fn read_all(&mut self, log: &Log) {
        let Some(store) = &self.store else { return };
        for why in store.clean_temps() {
            log!(
                log,
                "yori: what was left by a chat that ended or was being opened couldn't be deleted ({why:#}): tried again at the next start"
            );
        }
        for session in store.sessions() {
            self.read_kept(session, log);
        }
    }

    /// `session`'s chat as it is kept, had back if it can be: else left
    /// alone, a newer build's left alone, or moved aside, each said.
    pub(super) fn read_kept(&mut self, session: u64, log: &Log) {
        match self.read(session, log) {
            Ok(Read::Chat | Read::NoChat) => {}
            Ok(Read::LeftAlone(why, words)) => {
                log!(
                    log,
                    "yori: the chat of session #{session:016x} is left as it is, read again at the next ask: {words}"
                );
                self.left_alone.insert(session, why);
            }
            Ok(Read::TooNew(format)) => {
                log!(log, "yori: the chat of session #{session:016x} is in a newer format ({format}): left alone");
                self.too_new.insert(session);
            }
            Err(why) => self.set_aside(session, &why, log),
        }
    }

    /// `session`'s chat as it is kept, in memory from now on.
    fn read(&mut self, session: u64, log: &Log) -> Result<Read, String> {
        let Some(store) = &self.store else { return Err("this machine relays no chat".into()) };
        let (read, lost) = match read_back(store.read(session))? {
            Found::Chat(read, lost, unremoved) => {
                unremoved_said(session, &unremoved, log);
                (read, lost)
            }
            Found::Not(not_read) => return Ok(not_read),
        };
        // Without its keys it can't be checked: left as it is, for a key
        // that may come back.
        let relaying = match self.relaying() {
            Ok(relaying) => relaying,
            Err(why) => return Ok(Read::LeftAlone(WhyWaits::RelayKeys, format!("{why:#}"))),
        };
        let mut chat = SessionChat::restore(relaying, *read)?;
        // An item that read whole and is no item is lost to whoever was
        // owed it.
        lost.into_iter().for_each(|order| chat.lost(order));
        // What no device is owed any more goes, as a tidy after a change
        // whose last sync failed would have.
        if let Some(store) = &self.store {
            store.let_go(session, &chat.take_unsaved().dropped);
        }
        self.chats.insert(session, chat);
        Ok(Read::Chat)
    }

    /// `session`'s chat, left as it is when it was read, had back now if
    /// it can be, as one read at start is. Not while sealed: reading it
    /// back tidies its folder, and what is found moves it aside, none of
    /// which a sealed daemon does.
    pub(super) fn read_again(&mut self, session: u64, log: &Log) {
        if !self.left_alone.contains_key(&session) || self.sealed {
            return;
        }
        match self.read(session, log) {
            Ok(Read::LeftAlone(why, _)) => drop(self.left_alone.insert(session, why)),
            Ok(Read::Chat) => {
                self.left_alone.remove(&session);
                self.untold.changed.push(session);
                // Its re-add holds are known from now on.
                self.untold.holds_back = true;
                // Put in order as one read at start is, by its first tend.
                self.tend_chats(vec![session], log);
            }
            Ok(Read::NoChat) => drop(self.left_alone.remove(&session)),
            Ok(Read::TooNew(_)) => {
                self.left_alone.remove(&session);
                self.too_new.insert(session);
            }
            Err(why) => {
                self.left_alone.remove(&session);
                self.set_aside(session, &why, log);
            }
        }
    }

    fn set_aside(&mut self, session: u64, why: &str, log: &Log) {
        let Some(store) = &self.store else { return };
        let aside = store.set_aside(session).map_or_else(|e| format!("{e:#}"), |to| to.display().to_string());
        log!(log, "yori: the chat of session #{session:016x} couldn't be read ({why}): moved aside ({aside})");
    }

    /// `session` ended: nothing of it is kept, its `next` among it,
    /// its folder renamed out of place and removed, best effort (one left
    /// is deleted at start, its session not live).
    pub(super) fn forget(&mut self, session: u64, log: &Log) {
        self.chats.remove(&session);
        self.next.remove(&session);
        self.too_new.remove(&session);
        self.left_alone.remove(&session);
        self.unended.remove(&session);
        self.waiting_since.remove(&session);
        self.refused_since.remove(&session);
        self.wants_room.remove(&session);
        if let Some(Err(why)) = self.store.as_ref().map(|store| store.delete(session)) {
            log!(log, "yori: the chat of session #{session:016x} couldn't be deleted: {why:#}");
        }
    }
}

/// Say each file of `session`'s chat nothing names that couldn't be
/// removed as it was read, once for each read.
fn unremoved_said(session: u64, unremoved: &[String], log: &Log) {
    for why in unremoved {
        log!(
            log,
            "yori: what a write that died left of the chat of session #{session:016x} couldn't be deleted ({why}): tried again at the next start"
        );
    }
}

/// What the store read of `session`'s place: a chat, or what that makes
/// of it when it read none; `Err` when it is damage.
fn read_back(kept: Kept) -> Result<Found, String> {
    match kept {
        Kept::Chat { read, lost, unremoved } => Ok(Found::Chat(read, lost, unremoved)),
        Kept::NoChat => Ok(Found::Not(Read::NoChat)),
        Kept::TooNew(format) => Ok(Found::Not(Read::TooNew(format))),
        Kept::Unreadable(why) => Ok(Found::Not(Read::LeftAlone(WhyWaits::Unreadable, why))),
        Kept::Damaged(why) => Err(why),
    }
}

/// What the store found in a session's place.
enum Found {
    /// A chat's files, and the orders of the items it counts that read
    /// whole and are no items.
    /// And why each file nothing names couldn't be removed.
    Chat(Box<ReadBack>, Vec<u64>, Vec<String>),
    /// No chat to have back, as this says.
    Not(Read),
}

/// What reading one session's kept chat came to.
enum Read {
    Chat,
    /// None in its place.
    NoChat,
    /// Its chat is kept, and can't be had back now, for why (in words, for
    /// the log): left where it is.
    LeftAlone(WhyWaits, String),
    /// A newer build's: left where it is.
    TooNew(u32),
}
