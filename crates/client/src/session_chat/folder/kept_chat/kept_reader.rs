//! Reading the chat a home keeps of one session, for
//! a client to tell: each file once, a few at a time, chat by chat in the
//! order of the home's own record of the session's chats (one it has no
//! entry of last, by the machine's times), each restart and rejoin told
//! at its place ([`restart_lines`]), what a chat never opened set aside
//! before the chat whose sequence number it carries, or last. No message is kept twice (a newcomer's history
//! holds only what was ordered before the commit that let it in, and one
//! kept on joining again leaves out what this home kept already:
//! `work::history`), so a reader tells each entry as it reads it, and
//! remembers of each chat only how far it read ([`ChatRead`]), however
//! long the chat runs.

use crate::session_chat::events::{Entry, Failure, Happened, MessageNumber, Placed};
use crate::session_chat::folder::chat_folder::{Locked, hex, unhex};
use crate::session_chat::folder::kept_chat::kept::{
    Kept, KeptHole, KeptMessage, KeptNumbers, decoded, is_given_up, number_of, relay_time, said,
};
use crate::session_chat::folder::kept_chat::restart_lines::{self, LinesTold};
use crate::session_chat::folder::kept_chat::{given_up, stillborn};
use crate::session_chat::folder::sessions::chats_record::ChatsRecord;
use crate::session_chat::folder::sessions::session_files::SessionFiles;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// What a chat's state says this home took it through (`None` when it
/// holds no state of it): every file of an order at or before it is
/// final.
pub(crate) type TakenOf<'a> = &'a dyn Fn(&[u8]) -> Result<Option<u64>, Failure>;

/// Follows what a session's kept chat holds, telling each entry once.
#[derive(Default)]
pub(crate) struct KeptReader {
    chats: HashMap<Vec<u8>, ChatRead>,
    /// The stillborn messages' files read ([`stillborn`]).
    stillborn_read: HashSet<String>,
    /// The line saying older chats were let go was told, or needs none.
    let_go_told: bool,
}

/// How far a reader read one chat. A file is named by the order of what
/// it keeps, and one at or before the order the chat's state took it
/// through is never written anew, so every such file read is remembered
/// by `through` alone. A file after it (this home's own message, kept as
/// the machine ordered it before this home took what came first) is
/// remembered by its name, as is each history (written once its gathering
/// ends, under the order of the join it came with), and each entry of a
/// message given up with the chat's state and what it became (written
/// whenever that is learnt, under its id, or its place and its id,
/// [`crate::session_chat::folder::kept_chat::given_up`]): one or two for each message given up, which
/// happens only as a chat's state goes with messages set aside.
#[derive(Default)]
struct ChatRead {
    /// Every file of an order at or before it was read.
    through: u64,
    /// The files read that `through` doesn't cover.
    read: BTreeSet<String>,
    /// When the chat began by the chat relay's clock, once a file says.
    start: Option<u64>,
    /// How far its restart and rejoin lines were told.
    lines: LinesTold,
}

/// One chat of a session, by its id, and its files a reader hasn't read.
struct UnreadChat {
    chat: Vec<u8>,
    folder: PathBuf,
    names: Vec<String>,
}

impl KeptReader {
    /// The entries kept since this reader last read, from at most
    /// `most_files` files not read before, chat by chat in the order the
    /// chats began, each chat's in the order kept; and whether files are
    /// left unread. A reader that reads all goes on until none are.
    pub(crate) fn read_next(
        &mut self,
        locked: &Locked,
        session: &SessionFiles,
        taken_of: TakenOf<'_>,
        most_files: usize,
    ) -> Result<(Vec<Entry>, bool), Failure> {
        let (mut entries, mut read) = (Vec::new(), 0);
        let read_already = |name: &str| self.stillborn_read.contains(name);
        let mut stillborn = stillborn::unread(locked, session, &read_already)?.into_iter().peekable();
        let record = ChatsRecord::read(locked, session)?;
        for UnreadChat { chat, folder, names } in self.unread_chats(locked, session, &record)? {
            // What a chat never opened set aside, at the place of the chat
            // whose sequence number it carries.
            let sequence = record.entry(&chat).map_or(u64::MAX, |entry| entry.sequence());
            while let Some(told) = stillborn.next_if(|told| told.sequence <= sequence) {
                self.stillborn_read.insert(told.name);
                entries.push(told.entry);
            }
            // Read only if a given-up entry is, and then once for the chat.
            let mut kept_elsewhere = KeptNumbers::of(session, &chat);
            let mut left = names.into_iter();
            for name in left.by_ref().take(most_files - read) {
                let kept = locked.read(&folder.join(&name))?.map(|bytes| decoded(&folder.join(&name), &bytes));
                let mut kept = kept.transpose()?.unwrap_or_default();
                if is_given_up(&name) {
                    kept = given_up::told(locked, kept, &mut kept_elsewhere)?;
                }
                let told: Vec<Entry> = kept.into_iter().flat_map(|kept| entry(&chat, kept)).collect();
                if let Some(first) = told.first() {
                    let lines = &mut self.chat(&chat).lines;
                    entries.extend(restart_lines::due(&record, &chat, lines, (order_of(&name), first.placed)));
                }
                entries.extend(told);
                self.chat(&chat).read.insert(name);
                read += 1;
            }
            self.settle(locked, &folder, &chat, taken_of(&chat)?)?;
            if left.next().is_some() {
                return Ok((self.let_go_first(&record, entries), true));
            }
        }
        // Those of a sequence no chat kept yet has: the session's next chat.
        for told in stillborn {
            self.stillborn_read.insert(told.name);
            entries.push(told.entry);
        }
        Ok((self.let_go_first(&record, entries), false))
    }

    /// `entries`, the first told by this reader led by a line saying how
    /// many older chats of the session were let go, when some were,
    /// placed as the entry it comes before.
    fn let_go_first(&mut self, record: &ChatsRecord, mut entries: Vec<Entry>) -> Vec<Entry> {
        let Some(first) = entries.first() else { return entries };
        if !std::mem::replace(&mut self.let_go_told, true) && record.chats_let_go() > 0 {
            let line = Entry { placed: first.placed, what: Happened::OlderChatsLetGo { count: record.chats_let_go() } };
            entries.insert(0, line);
        }
        entries
    }

    fn chat(&mut self, chat: &[u8]) -> &mut ChatRead {
        self.chats.entry(chat.to_vec()).or_default()
    }

    /// Each chat of the session with files this reader hasn't read, in
    /// the order of `record` (one it has no entry of last, by when it
    /// began), with those files in the order kept.
    fn unread_chats(
        &mut self,
        locked: &Locked,
        session: &SessionFiles,
        record: &ChatsRecord,
    ) -> Result<Vec<UnreadChat>, Failure> {
        let mut chats = Vec::new();
        for name in locked.names(&session.kept())? {
            let Some(chat) = unhex(&name) else { continue };
            let folder = session.kept().join(&name);
            let all = locked.names(&folder)?;
            let read = self.chat(&chat);
            let unread = |name: &&String| !read.has_read(name);
            let names: Vec<String> = all.iter().filter(unread).cloned().collect();
            if !names.is_empty() {
                let sequence = record.entry(&chat).map_or(u64::MAX, |entry| entry.sequence());
                let start = self.start_of(locked, &folder, &chat)?;
                chats.push(((sequence, start), UnreadChat { chat, folder, names }));
            }
        }
        chats.sort_by_key(|(place, _)| *place);
        Ok(chats.into_iter().map(|(_, chat)| chat).collect())
    }

    /// When the chat `chat` (kept in `folder`) began by the chat relay's
    /// clock, once a file of it says: the order chats are told in.
    fn start_of(&mut self, locked: &Locked, folder: &Path, chat: &[u8]) -> Result<Option<u64>, Failure> {
        if let Some(start) = self.chat(chat).start {
            return Ok(Some(start));
        }
        for name in locked.names(folder)? {
            let path = folder.join(name);
            let Some(bytes) = locked.read(&path)? else { continue };
            if let Some(start) = decoded(&path, &bytes)?.iter().find_map(relay_time) {
                self.chat(chat).start = Some(start);
                return Ok(Some(start));
            }
        }
        Ok(None)
    }

    /// Moves how far the chat `chat` was read as far as its files are
    /// read and final (to `taken`, what its state took it through; to its
    /// last file when this home holds no state of it, which then gets no
    /// file before those it has), and forgets the names that covers.
    fn settle(&mut self, locked: &Locked, folder: &Path, chat: &[u8], taken: Option<u64>) -> Result<(), Failure> {
        let names = locked.names(folder)?;
        let read = self.chat(chat);
        let final_through = taken.unwrap_or_else(|| names.iter().filter_map(|name| order_of(name)).max().unwrap_or(0));
        let first_unread = names.iter().filter(|name| !read.has_read(name)).filter_map(|name| order_of(name)).min();
        let through = first_unread.map_or(final_through, |order| final_through.min(order.saturating_sub(1)));
        read.through = read.through.max(through);
        let covered = read.through;
        read.read.retain(|name| order_of(name).is_none_or(|order| order > covered));
        Ok(())
    }
}

impl ChatRead {
    fn has_read(&self, name: &str) -> bool {
        order_of(name).is_some_and(|order| order <= self.through) || self.read.contains(name)
    }
}

/// The order a file is named by, unless it is a history, which is
/// written once its gathering ends and so may come after files of later
/// orders: remembered by its name alone.
fn order_of(name: &str) -> Option<u64> {
    let (digits, kind) = name.split_at_checked(20)?;
    match kind {
        "" | "j" => digits.parse().ok(),
        _ => None,
    }
}

/// What one kept thing of the chat `chat` is told as.
fn entry(chat: &[u8], kept: Kept) -> Vec<Entry> {
    let ordered = |order, at| Placed::Ordered { order, at };
    let not_ordered = |after| Placed::NotOrdered { after };
    match kept {
        Kept::Message { order, at, message } => vec![Entry { placed: ordered(order, at), what: said(chat, message) }],
        Kept::Joined { order, at, device, added_by } => {
            vec![Entry { placed: ordered(order, at), what: Happened::Joined { device, added_by } }]
        }
        Kept::Left { order, at, device, by } => {
            vec![Entry { placed: ordered(order, at), what: Happened::Left { device, by: by.shown() } }]
        }
        Kept::NotSent { after, message } => {
            let Unsent { number, sent_at, text, terminal } = Unsent::of(chat, message);
            vec![Entry { placed: not_ordered(after), what: Happened::NotSent { number, sent_at, text, terminal } }]
        }
        Kept::MaybeNotSent { after, message } => {
            let Unsent { number, sent_at, text, terminal } = Unsent::of(chat, message);
            let what = Happened::MaybeNotSent { number, sent_at, text, terminal };
            vec![Entry { placed: not_ordered(after), what }]
        }
        Kept::History { added_by, messages, holes } => passed_on(chat, added_by, messages, &holes),
    }
}

/// The history `added_by` passed on, each message in the order passed,
/// and after the message before each hole in a sender's counters a line
/// saying how many are missing; a hole whose
/// message before it this home kept already comes after them all.
fn passed_on(chat: &[u8], added_by: [u8; 32], messages: Vec<KeptMessage>, holes: &[KeptHole]) -> Vec<Entry> {
    let placed = Placed::PassedOn { by: added_by };
    let missing =
        |hole: &KeptHole| Entry { placed, what: Happened::NotPassedOn { sender: hole.sender, missing: hole.missing } };
    let before =
        |hole: &KeptHole, message: &KeptMessage| hole.sender == message.sender && hole.after == message.counter;
    let (placed_holes, elsewhere): (Vec<&KeptHole>, Vec<&KeptHole>) =
        holes.iter().partition(|hole| messages.iter().any(|message| before(hole, message)));
    let mut entries = Vec::with_capacity(messages.len() + holes.len());
    for message in messages {
        let hole = placed_holes.iter().find(|hole| before(hole, &message)).map(|hole| missing(hole));
        entries.push(Entry { placed, what: said(chat, message) });
        entries.extend(hole);
    }
    entries.extend(elsewhere.into_iter().map(missing));
    entries
}

/// What is told of this home's own message that wasn't, or may not have
/// been, sent.
struct Unsent {
    number: MessageNumber,
    sent_at: u64,
    text: String,
    terminal: Option<String>,
}

impl Unsent {
    fn of(chat: &[u8], message: KeptMessage) -> Unsent {
        let number = number_of(chat, &message);
        Unsent { number, sent_at: message.sent_at, text: message.text, terminal: message.terminal }
    }
}

/// The messages of the chat `chat` this home keeps, each once, in the
/// order kept: those passed on to it, and those ordered at or before
/// `through`. What a newcomer is passed (through the commit that let it
/// in), and what a history kept on joining again leaves out (all).
pub(crate) fn kept_messages(
    locked: &Locked,
    session: &SessionFiles,
    chat: &[u8],
    through: u64,
) -> Result<Vec<KeptMessage>, Failure> {
    let folder = session.kept().join(hex(chat));
    let (mut messages, mut seen) = (Vec::new(), HashSet::new());
    for name in locked.names(&folder)? {
        let path = folder.join(name);
        let Some(bytes) = locked.read(&path)? else { continue };
        for kept in decoded(&path, &bytes)? {
            let found = match kept {
                Kept::Message { order, message, .. } if order <= through => vec![message],
                Kept::History { messages, .. } => messages,
                Kept::Message { .. }
                | Kept::Joined { .. }
                | Kept::Left { .. }
                | Kept::NotSent { .. }
                | Kept::MaybeNotSent { .. } => Vec::new(),
            };
            messages.extend(found.into_iter().filter(|message| seen.insert((message.sender, message.counter))));
        }
    }
    Ok(messages)
}

#[cfg(test)]
impl KeptReader {
    /// How many things it remembers of how far it read.
    fn remembered(&self) -> usize {
        self.chats.values().map(|chat| 1 + chat.read.len()).sum()
    }
}

#[cfg(test)]
mod tests;
