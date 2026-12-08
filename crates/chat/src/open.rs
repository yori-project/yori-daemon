//! Which of a home's chats are open: a chat's state is held once, since
//! two copies of one state would seal messages with the same keys.

use crate::error::Error;
use crate::id::ChatId;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

/// The chats of one home that are open now.
#[derive(Clone, Default)]
pub(crate) struct OpenChats(Arc<Mutex<HashSet<ChatId>>>);

impl OpenChats {
    /// Marks `id` open until what is returned is dropped; refused while
    /// it is open already.
    pub(crate) fn open(&self, id: ChatId) -> Result<OpenChat, Error> {
        if !self.0.lock().unwrap().insert(id.clone()) {
            return Err(Error::ChatOpen);
        }
        Ok(OpenChat { id, chats: self.clone() })
    }
}

/// One chat held open.
pub(crate) struct OpenChat {
    id: ChatId,
    chats: OpenChats,
}

impl Drop for OpenChat {
    fn drop(&mut self) {
        self.chats.0.lock().unwrap().remove(&self.id);
    }
}
