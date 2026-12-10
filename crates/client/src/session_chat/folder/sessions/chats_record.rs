//! A home's own record of a session's chats:
//! `machines/<machine>/<session>/chats`, the
//! chats in the order this home had them, each with the sequence number
//! this home gave it, its id and its epoch as this home holds it. An
//! entry is written when the chat's opening is answered (epoch 0) or this
//! home joins it (the welcome's epoch), before anything of it is kept,
//! and its epoch with every commit taken, before the state: so whether a
//! state is held or not (given up, or moved aside), the record says the
//! last epoch this home held there. Every entry has one. Past the most
//! chats a session keeps, the oldest go, counted.
//!
//! What orders a session's kept chats, places what a chat never opened
//! set aside ([`super::super::kept_chat::stillborn`]), and tells a reused
//! id from the same chat. A file that can't be read is moved aside, with
//! why beside it, and the record starts empty (as one put back from an
//! older copy, it then lacks chats); a later release's is refused in
//! words. A time this home came into a chat that a later release recorded
//! and this one doesn't understand is kept whole, and its number is never
//! given again.

pub(in crate::session_chat::folder) mod file;

use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat::chat_state::chat_folder;
use crate::session_chat::folder::chat_file::{Loaded, Opened};
use crate::session_chat::folder::chat_folder::{Locked, hex};
use crate::session_chat::folder::sessions::session_files::{MACHINES, SessionFiles};
use crate::wire::yori::files::m1 as wire;
use file::{CHAT_CHATS, with_kept_rejoins};
use std::path::PathBuf;
use yori_proto::keeping::Kept;

/// The record's file, in the session's folder.
const CHATS_FILE: &str = "chats";

/// The most chats a session's record keeps: past that the oldest goes,
/// with its kept chat and its last epoch (a welcome into its id later is
/// a new chat, nothing of the old kept to mix with it).
pub(crate) const MOST_CHATS: usize = 64;

/// The most rejoins of one chat a record keeps, counting those let go.
pub(crate) const MOST_REJOINS: usize = 64;

/// A session's chats as this home had them, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ChatsRecord {
    entries: Vec<ChatEntry>,
    /// The chats let go past the most kept, oldest first.
    chats_let_go: u64,
}

/// One chat of a session, as this home had it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChatEntry {
    /// The chat's id, all 32 bytes.
    pub(crate) id: Vec<u8>,
    /// The chat's epoch as this home last held it.
    pub(crate) epoch: u64,
    /// Each time this home came into it, oldest first: how it first had
    /// it, then each rejoin (the last [`MOST_REJOINS`]). Never empty with
    /// `kept_came_in`.
    pub(crate) came_in: Vec<CameIn>,
    /// The numbers of the times this home came into it that a later
    /// release recorded and this one keeps whole without understanding:
    /// counted wherever numbers are, never shown.
    pub(crate) kept_came_in: Vec<u64>,
    /// The rejoins let go past the most kept.
    pub(crate) rejoins_let_go: u64,
}

/// One time this home came into a chat, with the number this home gave
/// it, counting from 1 across the session's chats and rejoins: never the
/// machine's word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CameIn {
    pub(crate) sequence: u64,
    pub(crate) how: How,
}

/// How this home came into a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum How {
    /// It opened it.
    Opened,
    /// A welcome let it in, at `order`, from `by`'s commit; `machine_itself`
    /// when that is the session's machine's own device, `accepted` when a
    /// person here accepted it (offered).
    Joined { by: [u8; 32], machine_itself: bool, accepted: bool, order: u64 },
}

/// A welcome whose chat id this home had in the session, with an epoch
/// not past the last it held there: it can't be the same chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NotAReAdd {
    pub(crate) held: u64,
}

impl ChatEntry {
    /// The number the chat took as this home first had it.
    pub(crate) fn sequence(&self) -> u64 {
        self.sequences().min().expect("an entry is never empty")
    }

    /// The number of every time this home came into it, those kept whole
    /// too.
    fn sequences(&self) -> impl Iterator<Item = u64> + '_ {
        self.came_in.iter().map(|came| came.sequence).chain(self.kept_came_in.iter().copied())
    }

    /// How this home last came into it, unless that is a time it keeps
    /// whole without understanding.
    pub(crate) fn last_how(&self) -> Option<How> {
        let last = self.came_in.last()?;
        let kept_later = self.kept_came_in.iter().any(|kept| *kept > last.sequence);
        (!kept_later).then_some(last.how)
    }
}

impl ChatsRecord {
    /// The session's record, as `files` keep it.
    pub(crate) fn read(locked: &Locked, files: &SessionFiles) -> Result<ChatsRecord, Failure> {
        Ok(load(locked, files)?.0)
    }

    /// The session's chats as this home had them, oldest first.
    pub(crate) fn entries(&self) -> &[ChatEntry] {
        &self.entries
    }

    /// How many of the session's chats were let go past the most kept.
    pub(crate) fn chats_let_go(&self) -> u64 {
        self.chats_let_go
    }

    /// The entry of the chat `id`, if this home had it.
    pub(crate) fn entry(&self, id: &[u8]) -> Option<&ChatEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    /// The sequence number the session's next chat, or rejoin, takes.
    pub(crate) fn next_sequence(&self) -> u64 {
        let last = self.entries.iter().flat_map(ChatEntry::sequences).max();
        last.map_or(1, |last| last + 1)
    }

    /// This home opened the chat `id`, at `epoch`: a new entry, numbered
    /// next, or the epoch of the one it has. The ids of the chats it let
    /// go of past [`MOST_CHATS`].
    pub(crate) fn opened(&mut self, id: &[u8], epoch: u64) -> Vec<Vec<u8>> {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) {
            entry.epoch = epoch;
            return Vec::new();
        }
        self.push(id, epoch, How::Opened)
    }

    /// A welcome let this home into the chat `id` at `epoch`, as `how`
    /// says: a new entry, numbered next, or a rejoin of the one it has,
    /// only past the last epoch this home held there. The same welcome
    /// recorded again (a join that died after it was recorded, taken
    /// again) changes nothing. The ids of the chats it let go of past
    /// [`MOST_CHATS`].
    pub(crate) fn joined(&mut self, id: &[u8], epoch: u64, how: How) -> Result<Vec<Vec<u8>>, NotAReAdd> {
        if let How::Joined { order, .. } = how {
            self.may_join(id, epoch, order)?;
        }
        let sequence = self.next_sequence();
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
            return Ok(self.push(id, epoch, how));
        };
        // Let through at the epoch it holds only as the same welcome.
        if epoch <= entry.epoch {
            return Ok(Vec::new());
        }
        entry.epoch = epoch;
        entry.came_in.push(CameIn { sequence, how });
        // Past the most, by one, or by more as a later release kept them.
        let past = entry.came_in.len().saturating_sub(MOST_REJOINS + 1);
        entry.came_in.drain(1..=past);
        entry.rejoins_let_go += u64::try_from(past).unwrap_or(u64::MAX);
        Ok(Vec::new())
    }

    /// Whether the welcome at `order` may let this home into the chat
    /// `id` at `epoch`: one it never had, one past the last epoch it held
    /// there, or the very welcome it was let in by, taken again.
    pub(crate) fn may_join(&self, id: &[u8], epoch: u64, order: u64) -> Result<(), NotAReAdd> {
        let Some(entry) = self.entry(id) else { return Ok(()) };
        let again =
            entry.epoch == epoch && matches!(entry.last_how(), Some(How::Joined { order: at, .. }) if at == order);
        match epoch > entry.epoch || again {
            true => Ok(()),
            false => Err(NotAReAdd { held: entry.epoch }),
        }
    }

    fn push(&mut self, id: &[u8], epoch: u64, how: How) -> Vec<Vec<u8>> {
        let came_in = vec![CameIn { sequence: self.next_sequence(), how }];
        self.entries.push(ChatEntry { id: id.to_vec(), epoch, came_in, kept_came_in: Vec::new(), rejoins_let_go: 0 });
        let past = self.entries.len().saturating_sub(MOST_CHATS);
        self.chats_let_go += u64::try_from(past).unwrap_or(u64::MAX);
        self.entries.drain(..past).map(|entry| entry.id).collect()
    }

    /// The chat `id` is at `epoch` now, if this home had it.
    pub(crate) fn at_epoch(&mut self, id: &[u8], epoch: u64) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) {
            entry.epoch = epoch;
        }
    }
}

/// The session's record, as `files` keep it, and what the file carries that
/// this release doesn't understand.
fn load(locked: &Locked, files: &SessionFiles) -> Result<(ChatsRecord, Option<Kept<wire::ChatChats>>), Failure> {
    let path = record_file(files);
    let loaded = match CHAT_CHATS.open(locked, &path)? {
        Opened::Missing => return Ok((ChatsRecord::default(), None)),
        Opened::Loaded(Loaded { value, kept }) => with_kept_rejoins(value, &kept).map(|record| (record, kept)),
        Opened::LeftAlone(why) => {
            return Err(Failure::Folder(format!(
                "this session's record of its chats was written by a later release ({why}): update yori to open it"
            )));
        }
        Opened::Damaged(why) => Err(why),
    };
    match loaded {
        Ok((record, kept)) => Ok((record, Some(kept))),
        Err(why) => {
            locked.set_aside(&path, &why)?;
            Ok((ChatsRecord::default(), None))
        }
    }
}

/// Writes `record`, whole or not at all, carrying what `kept` holds.
fn save(
    locked: &Locked,
    files: &SessionFiles,
    record: &ChatsRecord,
    kept: Option<Kept<wire::ChatChats>>,
) -> Result<(), Failure> {
    CHAT_CHATS.save(locked, &record_file(files), record, kept.as_ref()).map(drop)
}

fn record_file(files: &SessionFiles) -> PathBuf {
    files.folder().join(CHATS_FILE)
}

/// Whether this home's record of the session held a chat: it holds one,
/// or a damaged copy of it was moved aside (a record is only ever
/// written with a chat in it), so damage never reads as never in one.
pub(crate) fn held_a_chat(locked: &Locked, files: &SessionFiles) -> Result<bool, Failure> {
    if !ChatsRecord::read(locked, files)?.entries().is_empty() {
        return Ok(true);
    }
    Ok(locked.names(files.folder())?.iter().any(|name| yori_net::fs::is_set_aside(name, CHATS_FILE)))
}

/// This home opened the chat `id` of the session `files` keep, at
/// `epoch` (its opening answered, or a status showed it): recorded at
/// once, and the kept chats let go of past the most deleted.
pub(crate) fn record_opened(locked: &Locked, files: &SessionFiles, id: &[u8], epoch: u64) -> Result<(), Failure> {
    let (mut record, kept) = load(locked, files)?;
    let let_go = record.opened(id, epoch);
    save(locked, files, &record, kept)?;
    forget_kept(locked, files, &let_go)
}

/// A welcome let this home into the chat `id` of the session `files`
/// keep, at `epoch`, as `how` says: recorded at once, before anything of
/// it is kept, and the kept chats let go of past the most deleted. A
/// welcome into an id this home had here with an epoch not past the last
/// it held, or one it had under another machine or session, is refused,
/// recording nothing: it can't be the same chat.
pub(crate) fn record_joined(
    locked: &Locked,
    files: &SessionFiles,
    (id, epoch): (&[u8], u64),
    how: How,
) -> Result<(), Failure> {
    if kept_elsewhere(locked, files, id)? {
        return Err(kept_elsewhere_refused());
    }
    let (mut record, kept) = load(locked, files)?;
    let let_go = record.joined(id, epoch, how).map_err(|not| not_a_re_add(epoch, not))?;
    save(locked, files, &record, kept)?;
    forget_kept(locked, files, &let_go)
}

/// Refused, recording nothing, unless the welcome at `order` may let
/// this home into the chat `id` of the session `files` keep, at `epoch`,
/// as [`record_joined`] says: checked before anything decides who the
/// welcome is from (the chat's id is checked before its adder).
pub(crate) fn may_join(
    locked: &Locked,
    files: &SessionFiles,
    (id, epoch): (&[u8], u64),
    order: u64,
) -> Result<(), Failure> {
    if kept_elsewhere(locked, files, id)? {
        return Err(kept_elsewhere_refused());
    }
    ChatsRecord::read(locked, files)?.may_join(id, epoch, order).map_err(|not| not_a_re_add(epoch, not))
}

fn kept_elsewhere_refused() -> Failure {
    Failure::Chat("the machine let this home into a chat it was in under another machine or session: refused".into())
}

fn not_a_re_add(epoch: u64, NotAReAdd { held }: NotAReAdd) -> Failure {
    Failure::Chat(format!(
        "the machine let this home into a chat it had here with an epoch ({epoch}) not past the last it held there \
         ({held}): it can't be the same chat, refused"
    ))
}

/// Whether a chat `id` is in the record of any session but the one
/// `files` keep, under any machine: every such check reads the records,
/// never the kept chats.
fn kept_elsewhere(locked: &Locked, files: &SessionFiles, id: &[u8]) -> Result<bool, Failure> {
    let machines = std::path::Path::new(MACHINES);
    for machine in locked.names(machines)? {
        for session in locked.names(&machines.join(&machine))? {
            let other = SessionFiles::in_folder(machines.join(&machine).join(&session));
            if other.folder() != files.folder() && ChatsRecord::read(locked, &other)?.entry(id).is_some() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Deletes what the session keeps of each of `chats`, let go of past the
/// most a record keeps, and its files (its sent counter): no session
/// holds it any more, a chat's id being in one session's record alone.
fn forget_kept(locked: &Locked, files: &SessionFiles, chats: &[Vec<u8>]) -> Result<(), Failure> {
    for chat in chats {
        locked.remove(&files.kept().join(hex(chat)))?;
        locked.remove(&chat_folder(chat))?;
    }
    Ok(())
}

/// The chat `id` of the session `files` keep is at `epoch` now (a commit
/// taken): recorded at once, before the state.
pub(crate) fn record_epoch(locked: &Locked, files: &SessionFiles, id: &[u8], epoch: u64) -> Result<(), Failure> {
    let (mut record, kept) = load(locked, files)?;
    if record.entry(id).is_none_or(|entry| entry.epoch == epoch) {
        return Ok(());
    }
    record.at_epoch(id, epoch);
    save(locked, files, &record, kept)
}

#[cfg(test)]
mod tests;
