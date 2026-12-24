//! Sessions and their terminals: the [`Client`] calls that list, arrange,
//! start, end, keep, move and leave them, the lists kept current
//! ([`SessionList`], [`PinList`]), and each session's history
//! ([`HistoryNewsList`]).

use crate::forking::ForkError;
use crate::{
    Arrange, CheckedEnd, Client, EndedSession, Error, HistoryNews, HistoryPage, PersonId, PinEdit, Pins, Runtime,
    Session, SessionId, Size, StartTerminal, Started, Terminal, TerminalId, v17,
};
use std::sync::Arc;
use tokio::sync::watch;

impl Client {
    /// Session `session`'s history, on a client of
    /// an Owner of its machine: up to `limit` entries (at most 500) before
    /// entry number `before` (or the newest), oldest first, and whether
    /// older ones are kept. `session` is its id, or its name; a session
    /// removed whose history is kept, by its id
    /// ([`Client::ended_sessions`]). Anyone else is refused as for a session
    /// they may not see.
    pub async fn session_history(
        &self,
        session: &SessionId,
        before: Option<u64>,
        limit: u32,
    ) -> Result<HistoryPage, Error> {
        let (core, session) = (self.core.clone(), session.as_str().to_string());
        self.runtime.run(async move { core.session_history(&session, before, limit).await }).await?
    }

    /// The sessions of this client's machine that were removed and whose
    /// history it keeps (30 days), the one that ended last first. An Owner
    /// of the machine only.
    pub async fn ended_sessions(&self) -> Result<Vec<EndedSession>, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.ended_sessions().await }).await?
    }

    /// Each new entry of this machine's session histories, as its daemon
    /// records it, on a client of an Owner of the machine; and
    /// [`HistoryNews::ReadAgain`] after a reconnect that came back with a
    /// fresh snapshot, when some may have been missed. Nothing is polled.
    pub fn history_news(&self) -> HistoryNewsList {
        HistoryNewsList { news: self.core.subscribe_history(), _runtime: self.runtime.clone() }
    }

    /// The sessions and their terminals now, then each change, as the
    /// daemon's events tell it: a terminal started
    /// elsewhere (the command line, another client) shows at once, and one
    /// whose program ended is listed exited, with its code, until it is
    /// removed. Who drives each terminal and who watches it are listed too.
    pub async fn sessions(&self) -> Result<SessionList, Error> {
        Ok(SessionList { sessions: self.core.subscribe(), _runtime: self.runtime.clone() })
    }

    /// One edit to `session`'s tabs and splits
    /// ([`Feature::Structure`](crate::Feature::Structure)): the daemon orders
    /// edits, and refuses one that no longer fits with its reason (`that pane
    /// was closed on desktop`), or a Viewer's. Returns once the session list
    /// shows it. While another machine isn't answering it is refused at once,
    /// never queued (its structure is read-only meanwhile).
    pub async fn arrange(&self, session: &SessionId, edit: Arrange) -> Result<(), Error> {
        let (core, session) = (self.core.clone(), session.as_str().to_string());
        self.runtime.run(async move { core.arrange(&session, edit).await }).await?
    }

    /// The machine's pins and groups now, then each change:
    /// `None` where this home isn't an Owner of the machine (a member is
    /// never sent them), or before the first snapshot.
    pub fn pins(&self) -> PinList {
        PinList { pins: self.core.subscribe_pins(), _runtime: self.runtime.clone() }
    }

    /// One edit to the machine's pins (an Owner of the machine only): a
    /// new pin's folder must be a folder there, and is kept as resolved.
    /// Returns once [`Client::pins`] shows it.
    pub async fn edit_pins(&self, edit: PinEdit) -> Result<(), Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.edit_pins(edit).await }).await?
    }

    /// Start a terminal; it keeps running when nobody is attached. Once it
    /// is listed.
    pub async fn start(&self, what: StartTerminal) -> Result<Started, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.start(what).await }).await?
    }

    /// Ask the machine to fork the live agent's saved conversation in a new
    /// private session in the same folder. The source keeps running. Returns
    /// exact destination IDs immediately after confirmation, before listing delivery.
    /// Without [`crate::Feature::ForkConversation`]
    /// nothing is sent. A lost answer never triggers a retry.
    pub async fn fork_conversation(&self, terminal: &TerminalId, size: Size, keep: bool) -> Result<Started, ForkError> {
        let (core, terminal) = (self.core.clone(), terminal.as_str().to_string());
        self.runtime
            .run(async move { core.fork_conversation(terminal, size, keep).await })
            .await
            .map_err(ForkError::Unknown)?
    }

    /// End a terminal's program (product.md: ask the person first).
    /// Returns once it has ended; it stays listed, exited, until removed.
    pub async fn end(&self, terminal: &TerminalId) -> Result<(), Error> {
        let (core, terminal) = (self.core.clone(), terminal.as_str().to_string());
        self.runtime.run(async move { core.end(&terminal).await }).await?
    }

    /// End a terminal's program only if nobody is on it but this
    /// connection and `others` (take them from [`Terminal::others`]):
    /// its daemon decides at the moment of ending, so someone who started
    /// watching meanwhile is named in [`CheckedEnd::Watched`] and nothing
    /// ends. Each outcome is the daemon's, as a value; to a daemon without
    /// [`crate::Feature::CheckedEnd`] nothing is sent ([`CheckedEnd::NotChecked`]).
    /// [`CheckedEnd::Ended`] returns once it has ended, as [`Client::end`]
    /// does, so a [`Client::remove`] after finds it ended. `Err` when there
    /// was no answer (no connection, closed), or, as for [`Client::end`],
    /// when it still runs long after it was ended.
    pub async fn end_checked(&self, terminal: &TerminalId, others: &[PersonId]) -> Result<CheckedEnd, Error> {
        let (core, terminal, others) = (self.core.clone(), terminal.as_str().to_string(), others.to_vec());
        self.runtime.run(async move { core.end_checked(&terminal, &others).await }).await?
    }

    /// Remove a terminal that has exited from the list: an
    /// Owner any, an Editor one they started. Refused for one that is
    /// still running. Returns once the list no longer has it.
    pub async fn remove(&self, terminal: &TerminalId) -> Result<(), Error> {
        let (core, terminal) = (self.core.clone(), terminal.as_str().to_string());
        self.runtime.run(async move { core.remove(&terminal).await }).await?
    }

    /// Take `terminal`, of a shared session, into a new session of its
    /// machine of this person's own
    /// ([`Feature::PrivateMove`](crate::Feature::PrivateMove)): named after the
    /// old one with a number (`api-2`), the terminal running on, uninterrupted,
    /// with its id, its screen and its scrollback. The daemon decides: an owner
    /// of the session only, never a solo session's, and never a terminal that
    /// is its tab's only pane; it closes everyone else's attachments on it,
    /// telling them nothing of why ([`Event::Detached`](crate::Event::Detached)
    /// with no reason), and ends control of it. A machine whose yori is older
    /// is refused here at once, saying so. Returns the new session, once the
    /// list has it.
    pub async fn move_to_private(&self, terminal: &TerminalId) -> Result<SessionId, Error> {
        let (core, terminal) = (self.core.clone(), terminal.as_str().to_string());
        self.runtime.run(async move { core.move_to_private(&terminal).await }).await?
    }

    /// Keep a running terminal, or stop keeping it ([`Terminal::keep`]).
    /// Returns once the list says so.
    pub async fn keep(&self, terminal: &TerminalId, keep: bool) -> Result<(), Error> {
        let (core, terminal) = (self.core.clone(), terminal.as_str().to_string());
        self.runtime.run(async move { core.keep(&terminal, keep).await }).await?
    }

    /// The sessions and their terminals as the list has them now.
    pub fn sessions_now(&self) -> Vec<Session> {
        self.core.subscribe().borrow().clone()
    }

    /// The name of session `id`, as the list has it now.
    pub fn session_name(&self, id: &SessionId) -> Option<String> {
        self.core.subscribe().borrow().iter().find(|s| s.id == *id).map(|s| s.name.clone())
    }

    /// The terminal `address` names (`session/terminal`, `session` when it
    /// has one, or an id), as the list has it now.
    pub fn terminal(&self, address: &str) -> Option<Terminal> {
        v17::sessions::find(&self.core.subscribe().borrow(), address).cloned()
    }

    /// Leave a session: every attachment to its terminals ends (each
    /// stops watching and driving), and this client is no longer listed
    /// among its members. Its terminals keep running.
    pub async fn leave(&self, session: &SessionId) -> Result<(), Error> {
        let (core, session) = (self.core.clone(), session.as_str().to_string());
        self.runtime.run(async move { core.leave(&session).await }).await?
    }

    /// Leave a session for good
    /// ([`Feature::LeaveForGood`](crate::Feature::LeaveForGood)): this home's
    /// key gives up its role there, so every connection with it stops watching
    /// (this one leaves it and stays open), and joining again needs a new
    /// invite. A member's only, of a machine that shares sessions with this
    /// home: an Owner of the machine has nothing to give up, and is refused, as
    /// is a session it has no role in.
    pub async fn leave_for_good(&self, session: &SessionId) -> Result<(), Error> {
        let (core, session) = (self.core.clone(), session.as_str().to_string());
        self.runtime.run(async move { core.leave_for_good(&session).await }).await?
    }
}

/// The sessions and their terminals, kept current: [`Client::sessions`].
pub struct SessionList {
    sessions: watch::Receiver<Vec<Session>>,
    _runtime: Arc<Runtime>,
}

impl SessionList {
    /// The sessions as they are now.
    pub fn now(&self) -> Vec<Session> {
        self.sessions.borrow().clone()
    }

    /// The sessions once they have changed (the latest, if they changed
    /// several times meanwhile); `None` once the client has shut down.
    pub async fn next(&mut self) -> Option<Vec<Session>> {
        self.sessions.changed().await.ok()?;
        Some(self.sessions.borrow_and_update().clone())
    }
}

/// The news of a machine's session histories: [`Client::history_news`].
pub struct HistoryNewsList {
    news: tokio::sync::broadcast::Receiver<HistoryNews>,
    _runtime: Arc<Runtime>,
}

impl HistoryNewsList {
    /// The next news; [`HistoryNews::ReadAgain`] too when this reader fell
    /// so far behind that entries were lost to it. `None` once the client
    /// has shut down.
    pub async fn next(&mut self) -> Option<HistoryNews> {
        match self.news.recv().await {
            Ok(news) => Some(news),
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Some(HistoryNews::ReadAgain),
            Err(tokio::sync::broadcast::error::RecvError::Closed) => None,
        }
    }

    /// The next news if any is waiting, without waiting for it.
    pub fn try_next(&mut self) -> Option<HistoryNews> {
        match self.news.try_recv() {
            Ok(news) => Some(news),
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => Some(HistoryNews::ReadAgain),
            Err(_) => None,
        }
    }
}

/// A machine's pins kept current: [`Client::pins`].
pub struct PinList {
    pins: watch::Receiver<Option<Pins>>,
    _runtime: Arc<Runtime>,
}

impl PinList {
    /// The pins as they are now (`None`: not sent to this home).
    pub fn now(&self) -> Option<Pins> {
        self.pins.borrow().clone()
    }

    /// The pins once they have changed (the latest, if they changed several
    /// times meanwhile); `None` once the client has shut down.
    pub async fn next(&mut self) -> Option<Option<Pins>> {
        self.pins.changed().await.ok()?;
        Some(self.pins.borrow_and_update().clone())
    }
}
