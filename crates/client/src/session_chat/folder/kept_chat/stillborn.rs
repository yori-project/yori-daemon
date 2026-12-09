//! What a chat that was never opened set aside (the
//! stillborn rule): a chat this home made whose opening was never
//! answered `Done` nor shown to it by a status goes without a trace under
//! its id. Anything set aside in it was never sent (the machine never
//! had the chat), and is kept at the session's level, under the sequence
//! number the session's next chat will take in its `chats` record, so it
//! is shown as not sent at that chat's place:
//! `machines/<machine>/<session>/stillborn/<sequence>-g<message id>`.
//! Within one sequence, two stillborn chats' messages are told in the
//! order the chats were given up, each chat's in the order of their
//! message numbers (their counters), never of the files' names.

use crate::session_chat::events::{Entry, Failure, Happened, MessageNumber, Placed};
use crate::session_chat::folder::chat::chat_state::{ChatStates, Unordered, chat_folder};
use crate::session_chat::folder::chat_folder::{Locked, hex};
use crate::session_chat::folder::kept_chat::kept::KeptMessage;
use crate::session_chat::folder::sessions::chats_record::ChatsRecord;
use crate::session_chat::folder::sessions::session_files::SessionFiles;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use yori_chat::MessageId;
use yori_net::file_format::{FileFormat, NotThisFormat};

/// What a stillborn message's file starts with: format 1, the only one
/// there has been.
const FORMAT: FileFormat =
    FileFormat { magic: b"yoristbn", writes: 1, reads: 1..=1, what: "a message of a chat never opened" };

/// The folder of a session's stillborn messages, in its folder.
const STILLBORN: &str = "stillborn";

/// How many digits a sequence number takes in a file's name: every
/// `u64`, so the names sort by it.
const SEQUENCE_DIGITS: usize = 20;

/// One message set aside in a chat never opened.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StillbornMessage {
    /// The chat it was sealed in: its number names it.
    chat: Vec<u8>,
    /// Which of the stillborn chats of its sequence it was in, counting
    /// from 1 in the order they were given up.
    nth: u64,
    message: KeptMessage,
}

/// A stillborn message as it is told, with where it goes.
pub(crate) struct Told {
    /// The sequence number of the chat it is shown at the place of.
    pub(crate) sequence: u64,
    /// Its file's name, which a reader remembers it read.
    pub(crate) name: String,
    pub(crate) entry: Entry,
    /// What orders it within its sequence.
    order: (u64, u64),
}

/// The chat `chat` of the session `files` keep, which this home made and
/// was never opened, goes without a trace under its id (its state, its own
/// files, anything kept), what it set aside, never sent, kept at the place
/// of the session's next chat; the session holds no chat.
pub(crate) fn give_up(locked: &Locked, states: &ChatStates, files: &SessionFiles, chat: &[u8]) -> Result<(), Failure> {
    let unordered = states.read(chat, |state| state.unordered.clone())?.unwrap_or_default();
    let sealed = |sent: &Unordered| Ok((sent.ciphertext.clone(), KeptMessage::of(&sent.sealed_message(chat)?)));
    let messages = unordered.iter().map(sealed).collect::<Result<Vec<_>, Failure>>()?;
    let sequence = ChatsRecord::read(locked, files)?.next_sequence();
    keep(locked, files, sequence, chat, &messages)?;
    states.delete(chat)?;
    locked.remove(&chat_folder(chat))?;
    locked.remove(&files.kept().join(hex(chat)))?;
    files.hold_no_chat(locked)
}

/// Keeps each of `messages` (the ciphertext each was sealed as, and the
/// message), set aside in the stillborn chat `chat`, as not sent at the
/// place of the session's chat numbered `sequence`.
pub(crate) fn keep(
    locked: &Locked,
    files: &SessionFiles,
    sequence: u64,
    chat: &[u8],
    messages: &[(Vec<u8>, KeptMessage)],
) -> Result<(), Failure> {
    if messages.is_empty() {
        return Ok(());
    }
    let nth = chats_already(locked, files, sequence, chat)? + 1;
    for (ciphertext, message) in messages {
        let kept = StillbornMessage { chat: chat.to_vec(), nth, message: message.clone() };
        let body = postcard::to_stdvec(&kept).map_err(|e| Failure::Folder(e.to_string()))?;
        let name = format!("{sequence:0SEQUENCE_DIGITS$}-g{}", hex(MessageId::of(ciphertext).as_bytes()));
        locked.write(&folder(files).join(name), &FORMAT.frame(&body))?;
    }
    Ok(())
}

/// Every stillborn message of the session, but those named in `read`, in
/// the order they are told: by sequence, then by the order the chats
/// were given up, then by message number.
pub(crate) fn unread(locked: &Locked, files: &SessionFiles, read: &dyn Fn(&str) -> bool) -> Result<Vec<Told>, Failure> {
    let mut told = Vec::new();
    for name in locked.names(&folder(files))?.into_iter().filter(|name| !read(name)) {
        let Some(sequence) = sequence_of(&name) else { continue };
        let Some(kept) = read_one(locked, &folder(files).join(&name))? else { continue };
        let number = MessageNumber { chat: kept.chat, sender: kept.message.sender, counter: kept.message.counter };
        let order = (kept.nth, kept.message.counter);
        let KeptMessage { sent_at, text, terminal, .. } = kept.message;
        let what = Happened::NotSent { number, sent_at, text, terminal };
        told.push(Told { sequence, name, entry: Entry { placed: Placed::NotOrdered { after: 0 }, what }, order });
    }
    told.sort_by_key(|told| (told.sequence, told.order));
    Ok(told)
}

/// How many stillborn chats other than `chat` set messages aside at
/// `sequence` already.
fn chats_already(locked: &Locked, files: &SessionFiles, sequence: u64, chat: &[u8]) -> Result<u64, Failure> {
    let mut chats: Vec<Vec<u8>> = Vec::new();
    for name in locked.names(&folder(files))?.into_iter().filter(|name| sequence_of(name) == Some(sequence)) {
        if let Some(kept) = read_one(locked, &folder(files).join(&name))?
            && kept.chat != chat
            && !chats.contains(&kept.chat)
        {
            chats.push(kept.chat);
        }
    }
    Ok(chats.len() as u64)
}

fn read_one(locked: &Locked, path: &std::path::Path) -> Result<Option<StillbornMessage>, Failure> {
    let Some(bytes) = locked.read(path)? else { return Ok(None) };
    let unreadable = |why: &dyn std::fmt::Display| Failure::Folder(format!("{} can't be read: {why}", path.display()));
    let body = match FORMAT.unframe(&bytes) {
        Ok(framed) => framed.body,
        Err(NotThisFormat::Newer(format)) => {
            return Err(Failure::Folder(format!(
                "{} was written by a newer yori (format {format}): update yori to read this chat",
                path.display()
            )));
        }
        Err(NotThisFormat::Unreadable(why)) => return Err(unreadable(&why)),
    };
    postcard::from_bytes(body).map(Some).map_err(|e| unreadable(&e))
}

fn sequence_of(name: &str) -> Option<u64> {
    let (digits, rest) = name.split_at_checked(SEQUENCE_DIGITS)?;
    rest.starts_with("-g").then(|| digits.parse().ok()).flatten()
}

fn folder(files: &SessionFiles) -> PathBuf {
    files.folder().join(STILLBORN)
}
