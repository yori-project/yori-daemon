//! Reading back the chats a machine relays: when the
//! daemon starts, and when a chat left alone is read again (at each ask
//! and tending). A chat whose files can't be read now (an I/O error), or
//! whose machine relays no chat now, is left alone and waits; a later
//! release's (a newer file major, or a feature this release lacks) is left
//! alone too, never written; only one whose files read whole and don't
//! decode, or that a power loss could not have left, is moved aside. One a
//! legacy reader read is written in this release's formats before it is
//! in memory, so before the daemon answers anyone.
//! Nothing that was written is ever read back to undo a change: a change
//! is in memory only once written ([`super::changing`]).

use super::Inner;
use super::session_chat::{ReadBack, SessionChat};
use super::store::Kept;
use crate::log::{Log, log};
use yori_proto::{FileLeftAlone, FileSetAside, WhyWaits};

impl Inner {
    /// Read every chat kept: one that can't be had back is moved aside
    /// (its files don't decode, or it names a relay identity that isn't
    /// this machine's), one left alone waits, a later release's is left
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
    /// alone, a later release's left alone, or moved aside, each said.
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
            Ok(Read::Newer(name, file)) => {
                log!(
                    log,
                    "yori: the chat of session #{session:016x} is a later release's, left as it is: {name}: {}",
                    file.why
                );
                self.too_new.insert(session, file);
            }
            Err(why) => self.set_aside(session, &why, log),
        }
    }

    /// `session`'s chat as it is kept, in memory from now on.
    fn read(&mut self, session: u64, log: &Log) -> Result<Read, String> {
        let Some(store) = &self.store else { return Err("this machine relays no chat".into()) };
        let (read, lost, unnamed) = match read_back(store.read(session))? {
            Found::Chat(read, lost, unnamed) => (read, lost, unnamed),
            Found::Not(not_read) => return Ok(not_read),
        };
        // Without its keys it can't be checked: left as it is, for a key
        // that may come back.
        let relaying = match self.relaying() {
            Ok(relaying) => relaying,
            Err(why) => return Ok(Read::LeftAlone(WhyWaits::RelayKeys, format!("{why:#}"))),
        };
        not_understood_said(session, read.carried.not_understood(), log);
        let mut chat = SessionChat::restore(relaying, *read)?;
        // An item that read whole and is no item is lost to whoever was
        // owed it.
        lost.into_iter().for_each(|order| chat.lost(order));
        // Had back, what nothing names goes, and so does what no device is
        // owed any more, as a tidy after a change whose last sync failed
        // would have. Not before: a chat left alone keeps every file.
        if let Some(store) = &self.store {
            unremoved_said(session, &store.tidy(session, &unnamed), log);
            store.let_go(session, &chat.take_unsaved().dropped);
        }
        self.keep_read(session, chat, log);
        Ok(Read::Chat)
    }

    /// `chat`, read back as `session`'s, in memory from now on. One a
    /// legacy reader read any file of is written in this release's formats
    /// first; a write that fails leaves that to its next change, said.
    fn keep_read(&mut self, session: u64, chat: SessionChat, log: &Log) {
        if !chat.is_legacy() {
            self.chats.insert(session, chat);
            return;
        }
        if let Err(why) = self.put(session, chat.clone(), log) {
            log!(
                log,
                "yori: the chat of session #{session:016x}, kept in an earlier release's formats, couldn't be written in this release's ({why:#}): its next change writes it so"
            );
            self.chats.insert(session, chat);
        }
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
            Ok(Read::Newer(_, file)) => {
                self.left_alone.remove(&session);
                self.too_new.insert(session, file);
                self.untold.files = true;
            }
            Err(why) => {
                self.left_alone.remove(&session);
                self.set_aside(session, &why, log);
                self.untold.files = true;
            }
        }
    }

    fn set_aside(&mut self, session: u64, why: &str, log: &Log) {
        let Some(store) = &self.store else { return };
        let aside = store.set_aside(session);
        let copy = aside.as_ref().ok().map(|to| to.display().to_string());
        self.set_aside.push(FileSetAside { kind: super::store::hot_kind().into(), copy });
        let aside = aside.map_or_else(|e| format!("{e:#}"), |to| to.display().to_string());
        log!(log, "yori: the chat of session #{session:016x} couldn't be read ({why}): moved aside ({aside})");
    }

    /// `session` ended: nothing of it is kept, its `next` among it,
    /// its folder renamed out of place and removed, best effort (one left
    /// is deleted at start, its session not live).
    pub(super) fn forget(&mut self, session: u64, log: &Log) {
        self.chats.remove(&session);
        self.next.remove(&session);
        self.untold.files |= self.too_new.remove(&session).is_some();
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
/// removed once the chat was had back, once for each read.
fn unremoved_said(session: u64, unremoved: &[String], log: &Log) {
    for why in unremoved {
        log!(
            log,
            "yori: what a write that died left of the chat of session #{session:016x} couldn't be deleted ({why}): tried again at the next start"
        );
    }
}

/// Say how many items of `session`'s chat's files this release can't
/// understand, when there are any: kept whole and written back.
fn not_understood_said(session: u64, count: usize, log: &Log) {
    if count > 0 {
        let items = crate::file_body::not_understood_items(count);
        log!(log, "yori: the chat of session #{session:016x} holds {items}: kept as they are, never acted on");
    }
}

/// What the store read of `session`'s place: a chat, or what that makes
/// of it when it read none; `Err` when it is damage.
fn read_back(kept: Kept) -> Result<Found, String> {
    match kept {
        Kept::Chat { read, lost, unnamed } => Ok(Found::Chat(read, lost, unnamed)),
        Kept::NoChat => Ok(Found::Not(Read::NoChat)),
        Kept::Newer(name, file) => Ok(Found::Not(Read::Newer(name, file))),
        Kept::Unreadable(why) => Ok(Found::Not(Read::LeftAlone(WhyWaits::Unreadable, why))),
        Kept::Damaged(why) => Err(why),
    }
}

/// What the store found in a session's place.
enum Found {
    /// A chat's files, the orders of the items it counts that read whole
    /// and are no items, and the files nothing names.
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
    /// A later release's: which file, and what it is: left where it is.
    Newer(String, FileLeftAlone),
}
