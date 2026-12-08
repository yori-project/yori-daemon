//! What a [`Client`] asks of a session's chat on its machine:
//! watching it, opening it, posting to it, and the key packages and
//! marks of what this device has taken and read.

use crate::{Client, Error, SessionId, chat, v17};
use tokio::sync::mpsc;

impl Client {
    /// Watch `session`'s chat on this client's machine:
    /// the chat as its daemon knows it, what it holds for this client's
    /// device (again whatever wasn't said taken, [`Client::chat_taken`]),
    /// each thing posted from then on, and the chat's status as it
    /// changes ([`chat::Watch::next`]). The watch is kept across
    /// connections. Anyone with a role in the session may; a daemon
    /// without [`Feature::Chat`](crate::Feature::Chat) is never asked. Dropping the watch ends it.
    pub fn watch_chat(&self, session: &SessionId) -> Result<chat::Watch, Error> {
        self.core.needs_chat()?;
        let (told, events) = mpsc::channel(64);
        // Not aborted when the watch is dropped: it then sees its events
        // end and closes the watch's channel first.
        let watching = v17::chat::run(self.core.clone(), session.as_str().to_string(), told);
        self.runtime.rt.as_ref().ok_or(Error::Closed)?.spawn(watching);
        Ok(chat::Watch { events, _runtime: self.runtime.clone() })
    }

    /// Open `session`'s chat with the public state of a chat this device
    /// made, naming the machine's relay identity ([`chat::Status::relay`]). A
    /// session has one chat, the first opened.
    pub async fn open_chat(
        &self,
        session: &SessionId,
        public_state: Vec<u8>,
    ) -> Result<Result<(), chat::Refusal>, Error> {
        let (core, session) = (self.core.clone(), session.as_str().to_string());
        self.runtime.run(async move { core.open_chat(&session, public_state).await }).await?
    }

    /// Post to `session`'s chat, from a device in it:
    /// where the machine ordered it, once it is held for every device it
    /// is for, or how it was refused, with nothing passed on.
    pub async fn post_chat(
        &self,
        session: &SessionId,
        post: chat::Post,
    ) -> Result<Result<chat::Posted, chat::Refusal>, Error> {
        let (core, session) = (self.core.clone(), session.as_str().to_string());
        self.runtime.run(async move { core.post_chat(&session, post).await }).await?
    }

    /// These are this device's key packages for `session`'s chat, in
    /// place of any the machine held: a device not in the
    /// chat that gave some waits to be let in.
    pub async fn give_chat_key_packages(
        &self,
        session: &SessionId,
        packages: Vec<Vec<u8>>,
    ) -> Result<Result<(), chat::Refusal>, Error> {
        let (core, session) = (self.core.clone(), session.as_str().to_string());
        self.runtime.run(async move { core.give_chat_key_packages(&session, packages).await }).await?
    }

    /// One key package of `device` for `session`'s chat, to add exactly
    /// the device this client let in: given once.
    pub async fn chat_key_package(
        &self,
        session: &SessionId,
        device: chat::DeviceKey,
    ) -> Result<Result<Vec<u8>, chat::Refusal>, Error> {
        let (core, session) = (self.core.clone(), session.as_str().to_string());
        self.runtime.run(async move { core.chat_key_package(&session, device).await }).await?
    }

    /// This device has taken, and kept, every item of `session`'s chat
    /// `chat` (its id) up to the one with order `through`: the machine
    /// holds them for it no longer. Nothing changes when `chat` isn't the
    /// session's chat now.
    pub async fn chat_taken(
        &self,
        session: &SessionId,
        chat: &[u8],
        through: u64,
    ) -> Result<Result<(), chat::Refusal>, Error> {
        let (core, session, chat) = (self.core.clone(), session.as_str().to_string(), chat.to_vec());
        self.runtime.run(async move { core.chat_taken(&session, &chat, through).await }).await?
    }

    /// This device's person has read `session`'s chat `chat` (its id)
    /// through the item with order `through`: the machine raises their read
    /// mark, never lowering it, and tells each of their watches what they
    /// haven't read now. Nothing changes when `chat` isn't the session's chat
    /// now.
    pub async fn chat_read(
        &self,
        session: &SessionId,
        chat: &[u8],
        through: u64,
    ) -> Result<Result<(), chat::Refusal>, Error> {
        let (core, session, chat) = (self.core.clone(), session.as_str().to_string(), chat.to_vec());
        self.runtime.run(async move { core.chat_read(&session, &chat, through).await }).await?
    }
}
