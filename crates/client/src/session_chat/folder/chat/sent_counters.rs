//! The last counter this home signed in each chat, in `chats/<id>/sent`: kept
//! when the chat's state is deleted, so a home let into a chat again never
//! signs a counter twice.

use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat::chat_state::chat_folder;
use crate::session_chat::folder::chat_folder::Locked;
use std::sync::Arc;
use yori_chat::{ChatId, SentCounters};

const FILE: &str = "sent";

#[derive(Clone)]
pub(crate) struct SentCounterFiles {
    locked: Arc<Locked>,
}

impl SentCounterFiles {
    pub(crate) fn new(locked: Arc<Locked>) -> SentCounterFiles {
        SentCounterFiles { locked }
    }
}

impl SentCounters for SentCounterFiles {
    type Error = Failure;

    fn last(&self, chat: &ChatId) -> Result<Option<u64>, Failure> {
        let Some(bytes) = self.locked.read(&chat_folder(chat.as_bytes()).join(FILE))? else { return Ok(None) };
        let counter = <[u8; 8]>::try_from(bytes.as_slice())
            .map_err(|_| Failure::Folder("a chat's sent counter can't be read".into()))?;
        Ok(Some(u64::from_be_bytes(counter)))
    }

    fn record(&mut self, chat: &ChatId, counter: u64) -> Result<(), Failure> {
        self.locked.write(&chat_folder(chat.as_bytes()).join(FILE), &counter.to_be_bytes())
    }
}
