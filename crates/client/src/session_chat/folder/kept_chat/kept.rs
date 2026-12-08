//! The chat a home keeps of one session: every message it
//! sent or read there, the history it was passed, and who joined and
//! left, as plain text (0600: whoever reads the home reads `device.key`
//! and the chat key too). It is kept when the home is removed from the
//! chat and when the chat's state is deleted, and goes 30 days after its
//! session ([`crate::session_chat::folder::kept_chat::retention`]).
//!
//! One file for each step that kept something, `kept/<chat>/<step>`,
//! written whole and named after the step: a step taken again (one that
//! died before its state was written) writes the same file again, and a
//! file once written is never changed, so a reader follows the chat by
//! the names it hasn't read yet ([`crate::session_chat::folder::kept_chat::kept_reader`]). The one change:
//! the entry of a message given up with its chat's state, emptied once
//! what became of it is kept ([`crate::session_chat::folder::kept_chat::given_up`]).

use crate::session_chat::events::{Failure, Happened, MessageNumber, Remover};
use crate::session_chat::folder::chat_folder::{Locked, hex};
use crate::session_chat::folder::sessions::session_files::SessionFiles;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;
use yori_chat::ChatMessage;
use yori_net::file_format::{FileFormat, NotThisFormat};

/// What a file of the kept chat starts with, and its format: 1, this
/// build's, the only one there has been.
const FORMAT: FileFormat = FileFormat { magic: b"yorikept", writes: 1, reads: 1..=1, what: "a kept chat's file" };

/// One thing kept.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    Message {
        /// Where the chat relay put it, and when by its clock.
        order: u64,
        at: u64,
        message: KeptMessage,
    },
    Joined {
        order: u64,
        at: u64,
        device: [u8; 32],
        added_by: [u8; 32],
    },
    Left {
        order: u64,
        at: u64,
        device: [u8; 32],
        by: KeptRemover,
    },
    /// The chat from before this home joined, as the device that added
    /// it passed it on: the messages this home didn't keep already, and
    /// the holes in what was passed, found in
    /// all of it, so a message this home kept before fills none.
    History {
        added_by: [u8; 32],
        messages: Vec<KeptMessage>,
        holes: Vec<KeptHole>,
    },
    /// This home's own message, sealed and never taken by the chat relay,
    /// put out of reach by the commit at `after`: it was never sent.
    NotSent {
        after: u64,
        message: KeptMessage,
    },
    /// This home's own message, sealed and not seen ordered when the
    /// chat's state went, after the item `after`: this home may have
    /// missed its echo, so it may have been sent.
    MaybeNotSent {
        after: u64,
        message: KeptMessage,
    },
}

/// A hole in a passed-on history: `sender` skipped `missing` counters
/// after its message `after` (`yori_chat::Hole`).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeptHole {
    pub(crate) sender: [u8; 32],
    pub(crate) after: u64,
    pub(crate) missing: u64,
}

impl KeptHole {
    /// The holes in `messages`, as passed on (`yori_chat::holes`, the one
    /// place that rule is).
    pub(crate) fn of(messages: &[ChatMessage]) -> Vec<KeptHole> {
        let sent = messages.iter().map(|message| (*message.sender().device().as_bytes(), message.counter()));
        let holes = yori_chat::holes(sent).into_iter();
        holes.map(|hole| KeptHole { sender: hole.sender, after: hole.after, missing: hole.missing }).collect()
    }
}

/// Who took a device out of the chat, as it is kept.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeptRemover {
    Machine,
    Device([u8; 32]),
    Newcomer,
}

impl KeptRemover {
    pub(super) fn shown(self) -> Remover {
        match self {
            KeptRemover::Machine => Remover::Machine,
            KeptRemover::Device(device) => Remover::Device(device),
            KeptRemover::Newcomer => Remover::Newcomer,
        }
    }
}

/// A message as it is kept: what is shown of it, and the signed bytes
/// that prove it to a newcomer (`ChatMessage::to_bytes`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeptMessage {
    pub(crate) sender: [u8; 32],
    /// By the sender's clock, in milliseconds since 1970.
    pub(crate) sent_at: u64,
    pub(crate) counter: u64,
    pub(crate) text: String,
    /// The terminal it was sent from, by its title, as its sender marked it.
    pub(crate) terminal: Option<String>,
    pub(crate) signed: Vec<u8>,
}

impl KeptMessage {
    pub(crate) fn of(message: &ChatMessage) -> KeptMessage {
        KeptMessage {
            sender: *message.sender().device().as_bytes(),
            sent_at: message.sent_at().unix_millis(),
            counter: message.counter(),
            text: message.text().as_str().to_string(),
            terminal: message.origin().map(|origin| origin.as_str().to_string()),
            signed: message.to_bytes(),
        }
    }
}

/// Where in the chat something was kept, which names its file.
#[derive(Clone, Copy, Debug)]
pub(crate) enum KeptAt {
    /// The item of the chat relay's with this order was taken, or the
    /// relay ordered this home's own message there.
    Item(u64),
    /// This home joined with the welcome of this order.
    Joined(u64),
    /// The history passed on to this home, which joined at this order.
    History(u64),
    /// This home's own message with this counter, kept as not sent once
    /// this home was up to date, after the item of this order.
    NotSent { after: u64, counter: u64 },
}

impl KeptAt {
    /// Its file's name: by order, a history just before the join it
    /// came with.
    fn name(self) -> String {
        match self {
            KeptAt::Item(order) => format!("{order:020}"),
            KeptAt::History(order) => format!("{order:020}h"),
            KeptAt::Joined(order) => format!("{order:020}j"),
            KeptAt::NotSent { after, counter } => format!("{after:020}n{counter:020}"),
        }
    }
}

/// Keeps what was taken of the chat `chat` at `at`.
pub(crate) fn keep(
    locked: &Locked,
    session: &SessionFiles,
    chat: &[u8],
    at: KeptAt,
    kept: &[Kept],
) -> Result<(), Failure> {
    if kept.is_empty() {
        return Ok(());
    }
    write(locked, &session.kept().join(hex(chat)).join(at.name()), kept)
}

/// Writes the file `path` of a kept chat, whole or not at all.
pub(super) fn write(locked: &Locked, path: &Path, kept: &[Kept]) -> Result<(), Failure> {
    let body = postcard::to_stdvec(kept).map_err(|e| Failure::Folder(e.to_string()))?;
    locked.write(path, &FORMAT.frame(&body))
}

/// `message`, kept of the chat `chat`, as it is told.
pub(super) fn said(chat: &[u8], message: KeptMessage) -> Happened {
    Happened::Message {
        number: number_of(chat, &message),
        sent_at: message.sent_at,
        text: message.text,
        terminal: message.terminal,
    }
}

/// The number of `message`, kept of the chat `chat`.
pub(super) fn number_of(chat: &[u8], message: &KeptMessage) -> MessageNumber {
    MessageNumber { chat: chat.to_vec(), sender: message.sender, counter: message.counter }
}

/// What one file of the kept chat at `path` holds, from its `bytes`. One
/// a newer build wrote is refused in words, and left as it is.
pub(super) fn decoded(path: &Path, bytes: &[u8]) -> Result<Vec<Kept>, Failure> {
    let unreadable = |why: &dyn std::fmt::Display| Failure::Folder(format!("{} can't be read: {why}", path.display()));
    let body = match FORMAT.unframe(bytes) {
        Ok(framed) => framed.body,
        Err(NotThisFormat::Newer(format)) => {
            return Err(Failure::Folder(format!(
                "{} was written by a newer yori (format {format}): update yori to read this chat",
                path.display()
            )));
        }
        Err(NotThisFormat::Unreadable(why)) => return Err(unreadable(&why)),
    };
    postcard::from_bytes(body).map_err(|e| unreadable(&e))
}

/// A message's identity in a kept chat: its sender and its counter.
pub(crate) type Number = ([u8; 32], u64);

impl KeptMessage {
    pub(crate) fn number(&self) -> Number {
        (self.sender, self.counter)
    }
}

/// The messages a session's kept chat holds other than in the entries of
/// the messages given up with a chat's state (as a message, in a history,
/// or as not sent), read whole once, the first time they are asked of:
/// one reading for all the asking a step does.
pub(crate) struct KeptNumbers<'a> {
    session: &'a SessionFiles,
    chat: &'a [u8],
    read: Option<HashSet<Number>>,
}

impl<'a> KeptNumbers<'a> {
    pub(crate) fn of(session: &'a SessionFiles, chat: &'a [u8]) -> KeptNumbers<'a> {
        KeptNumbers { session, chat, read: None }
    }

    /// Whether `message` is among them.
    pub(crate) fn hold(&mut self, locked: &Locked, message: &KeptMessage) -> Result<bool, Failure> {
        Ok(self.all(locked)?.contains(&message.number()))
    }

    pub(crate) fn all(&mut self, locked: &Locked) -> Result<&HashSet<Number>, Failure> {
        if self.read.is_none() {
            self.read = Some(read_numbers(locked, &self.session.kept().join(hex(self.chat)))?);
        }
        Ok(self.read.get_or_insert_default())
    }
}

fn read_numbers(locked: &Locked, folder: &Path) -> Result<HashSet<Number>, Failure> {
    let mut numbers = HashSet::new();
    for name in locked.names(folder)?.into_iter().filter(|name| !is_given_up(name)) {
        let path = folder.join(name);
        let Some(bytes) = locked.read(&path)? else { continue };
        for kept in decoded(&path, &bytes)? {
            let found = match kept {
                Kept::Message { message, .. } | Kept::NotSent { message, .. } => vec![message],
                Kept::History { messages, .. } => messages,
                Kept::Joined { .. } | Kept::Left { .. } | Kept::MaybeNotSent { .. } => Vec::new(),
            };
            numbers.extend(found.iter().map(KeptMessage::number));
        }
    }
    Ok(numbers)
}

/// What starts the name of a message's entry given up with its chat's
/// state ([`super::given_up`]), and, after an order, of what it became.
pub(super) const GIVEN_UP: char = 'g';
pub(super) const ANSWERED: char = 'a';

/// Whether the file `name` of a kept chat is a given-up message's entry.
pub(crate) fn is_given_up(name: &str) -> bool {
    name.starts_with(GIVEN_UP)
}

/// When the chat relay took what `kept` records, if it says.
pub(super) fn relay_time(kept: &Kept) -> Option<u64> {
    match kept {
        Kept::Message { at, .. } | Kept::Joined { at, .. } | Kept::Left { at, .. } => Some(*at),
        Kept::History { .. } | Kept::NotSent { .. } | Kept::MaybeNotSent { .. } => None,
    }
}
