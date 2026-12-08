//! The chat history, both ways: gathered piece by piece
//! from the one device that added this home, and sealed for a device
//! this home added from what it keeps.
//!
//! A newcomer keeps each sealed piece (`chats/<id>/pieces/<order>`) and
//! opens them all again with every piece that comes, so any client of
//! the home may take the next one, and a client that stopped loses
//! none. The pieces open only until this device's first commit, which
//! replaces the key they were sealed to: a history still incomplete then
//! is kept as far as it came.

use super::step::{Held, Step};
use super::take::refused;
use crate::chat::{DeviceKey, Item};
use crate::session_chat::events::{Failure, Refused};
use crate::session_chat::folder::chat::chat_home::{chat_failed, device_key};
use crate::session_chat::folder::chat::chat_state::{JoinedBy, PIECES, chat_folder};
use crate::session_chat::folder::kept_chat::given_up;
use crate::session_chat::folder::kept_chat::kept::{Kept, KeptAt, KeptHole, KeptMessage, KeptNumbers};
use crate::session_chat::folder::kept_chat::kept_reader::kept_messages;
use std::path::PathBuf;
use yori_chat::{ChatId, ChatMessage, History};

/// The most of a chat that is passed on to a newcomer, in bytes of
/// signed messages, the newest kept: the chat relay holds at most 2 MiB
/// that one device posted and others haven't taken, and the newcomer may be
/// away.
const MOST_PASSED_ON: usize = 1 << 20;

impl Step<'_> {
    /// Takes a piece of the chat history, while this home gathers one.
    pub(crate) fn take_piece(&self, held: &Held, item: &Item, piece: &[u8]) -> Result<Option<Refused>, Failure> {
        let new = self.states.read(&held.id, |state| state.taken < item.order)?.unwrap_or(false);
        let Some(joined) = self.gathering(&held.id)?.filter(|_| new) else { return Ok(None) };
        let mut history = self.gathered(held, &joined)?;
        let opened = held.chat.open_history(&mut history, piece);
        self.change(&held.id, |state| state.taken = item.order)?;
        if let Err(why) = opened {
            self.flush()?;
            return refusal_of(why).map(|why| Some(refused(item, &why)));
        }
        self.locked.write(&pieces(&held.id).join(format!("{:020}", item.order)), piece)?;
        self.go_on_gathering(&held.id, &joined, &history).map(|()| None)
    }

    /// The history kept once it is complete; until then, how far it came.
    fn go_on_gathering(&self, chat: &[u8], joined: &JoinedBy, history: &History) -> Result<(), Failure> {
        match history.is_complete() {
            true => self.keep_history(chat, joined, history),
            false => self.flush(),
        }
    }

    /// Ends the gathering before this device commits: what came so far
    /// is the history it keeps.
    pub(crate) fn stop_gathering(&self, held: &Held) -> Result<(), Failure> {
        let Some(joined) = self.gathering(&held.id)? else { return Ok(()) };
        let so_far = self.gathered(held, &joined)?;
        self.keep_history(&held.id, &joined, &so_far)
    }

    fn gathering(&self, chat: &[u8]) -> Result<Option<JoinedBy>, Failure> {
        let joined = self.states.read(chat, |state| state.joined.clone())?.flatten();
        Ok(joined.filter(|joined| joined.gathering))
    }

    /// The history as the pieces kept so far make it, each opened again:
    /// only pieces the device that added this home sealed are in it.
    fn gathered(&self, held: &Held, joined: &JoinedBy) -> Result<History, Failure> {
        let adder = device_key(joined.added_by)?;
        let mut history = History::from(adder);
        let folder = pieces(&held.id);
        for name in self.locked.names(&folder)? {
            let file = folder.join(name);
            let Some(piece) = self.locked.read(&file)? else { continue };
            // One that opened once and doesn't now (damaged on disk) is no
            // piece: it goes, and the history is what the rest make.
            if held.chat.open_history(&mut history, &piece).is_err() {
                self.locked.remove(&file)?;
            }
        }
        Ok(history)
    }

    /// Keeps what the history holds that this home doesn't keep already
    /// (one let in again is passed what it kept while it was in before):
    /// no message is kept twice. One of its own it gave up as maybe not
    /// sent is kept in the history, which shows it was sent, and its entry
    /// emptied after.
    fn keep_history(&self, chat: &[u8], joined: &JoinedBy, history: &History) -> Result<(), Failure> {
        let mut kept = KeptNumbers::of(&self.files, chat);
        let kept_already = kept.all(&self.locked)?;
        let passed = history.messages();
        let holes = KeptHole::of(&passed);
        let messages: Vec<KeptMessage> =
            passed.iter().map(KeptMessage::of).filter(|message| !kept_already.contains(&message.number())).collect();
        let given_up = given_up::unsure_among(&self.locked, self.in_chat(chat), &messages)?;
        let keep = match messages.is_empty() && holes.is_empty() {
            true => Vec::new(),
            false => vec![Kept::History { added_by: joined.added_by, messages, holes }],
        };
        self.change(chat, |state| {
            if let Some(joined) = &mut state.joined {
                joined.gathering = false;
            }
        })?;
        self.finish(chat, KeptAt::History(joined.order), &keep)?;
        given_up::passed_on(&self.locked, self.in_chat(chat), &given_up)?;
        self.locked.remove(&pieces(chat))
    }

    /// The chat this home keeps, sealed for the device `newcomer` it
    /// added by the commit at `added_at`: the newest messages ordered
    /// before it that fit, oldest first. What was ordered after reaches
    /// the newcomer itself, as what the machine holds for it.
    pub(crate) fn seal_history(
        &self,
        held: &Held,
        newcomer: &DeviceKey,
        added_at: u64,
    ) -> Result<Vec<Vec<u8>>, Failure> {
        let kept = kept_messages(&self.locked, &self.files, &held.id, added_at)?;
        let id = ChatId::from_bytes(held.id.clone());
        let mut passed: Vec<ChatMessage> = Vec::new();
        let mut size = 0;
        for message in kept.iter().rev() {
            size += message.signed.len();
            if size > MOST_PASSED_ON {
                break;
            }
            passed.push(ChatMessage::from_bytes(&id, &message.signed).map_err(|why| Failure::Chat(why.to_string()))?);
        }
        passed.reverse();
        let newcomer = device_key(*newcomer)?;
        held.chat.seal_history(&newcomer, &passed).map_err(chat_failed)
    }
}

/// A refusal, as what is told; anything else, a failure beneath.
fn refusal_of(error: yori_chat::Error) -> Result<yori_chat::Refusal, Failure> {
    match error {
        yori_chat::Error::Refused(why) => Ok(why),
        other => Err(chat_failed(other)),
    }
}

fn pieces(chat: &[u8]) -> PathBuf {
    chat_folder(chat).join(PIECES)
}
