//! Terminals and the sessions they are in: starting, ending, removing,
//! keeping, moving to a private session and attaching a terminal, and
//! leaving a session. Native forks return exact IDs without waiting for a list.

use super::Core;
use super::link::{Link, Opening, Waiter};
use super::sessions::{at_address, find};
use crate::forking::ForkError;
use crate::{Error, Feature, Session, SessionId, Size, StartTerminal, Started, TerminalState};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;
use yori_proto::{self as proto, ClientMsg, ServerMsg};

/// How long a request's change may take to reach the list after its
/// answer (the event and the answer travel apart on channel 0).
pub(super) const LISTED_WAIT: Duration = Duration::from_secs(10);

/// What a start with a conversation is told by a daemon too old to keep
/// one: the app never asks it.
const CONVERSATION_TOO_OLD: &str = "that machine's yori is older: it can't keep an agent's conversation (update it)";

/// How long an end ([`Core::until_ended`]) waits for the program to end:
/// longer than its holder's hangup, terminate, kill sequence (as `yori
/// kill`).
const END_WAIT: Duration = Duration::from_secs(10);

impl Core {
    /// Wait until the list passes `check`, at most `within`; whether it did.
    pub(super) async fn until_listed(&self, within: Duration, check: impl FnMut(&Vec<Session>) -> bool) -> bool {
        let mut list = self.sessions.subscribe();
        matches!(tokio::time::timeout(within, list.wait_for(check)).await, Ok(Ok(_)))
    }

    /// Attach `key` at `size` on `link`: the channel it opens. With
    /// `history`, the newest [`proto::MAX_HISTORY_LINES`] lines of its
    /// history come first.
    pub async fn attach(&self, link: &Arc<Link>, key: &str, size: Size, history: bool) -> Result<Opening, Error> {
        // A terminal is attached once per connection: one being detached
        // here closes first.
        link.until_closed(key).await;
        let id = self.id();
        let (reply, answer) = oneshot::channel();
        link.waiting.lock().unwrap().insert(id, Waiter::Attach { key: key.to_string(), history, reply });
        let (terminal, cols, rows) = (key.to_string(), size.cols, size.rows);
        let attach = if history {
            ClientMsg::AttachWithHistory { id, terminal, cols, rows, lines: proto::MAX_HISTORY_LINES }
        } else {
            ClientMsg::Attach { id, terminal, cols, rows }
        };
        if let Err(e) = link.send(0, &attach).await {
            link.waiting.lock().unwrap().remove(&id);
            return Err(e);
        }
        answer.await.map_err(|_| Error::Disconnected)?
    }

    pub async fn start(&self, what: StartTerminal) -> Result<Started, Error> {
        if what.conversation.is_some() && !self.can(Feature::Conversation) {
            return Err(Error::NotAnswered(CONVERSATION_TOO_OLD.into()));
        }
        let cwd = match what.folder {
            Some(folder) => match folder.into_os_string().into_string() {
                Ok(folder) => Some(folder),
                Err(folder) => return Err(Error::NotAnswered(format!("the folder {folder:?} isn't valid UTF-8"))),
            },
            None => None,
        };
        let (cols, rows, keep, command) = (what.size.cols, what.size.rows, what.keep, what.command);
        let conversation = what.conversation;
        let answer = self
            .ask(|id| match what.session {
                None => ClientMsg::Create { id, name: None, command, cwd, cols, rows, keep, conversation },
                Some(session) => ClientMsg::Start {
                    id,
                    session: session.as_str().into(),
                    name: None,
                    command,
                    cwd,
                    cols,
                    rows,
                    keep,
                    conversation,
                },
            })
            .await?;
        self.started(answer).await
    }

    pub async fn fork_conversation(&self, terminal: String, size: Size, keep: bool) -> Result<Started, ForkError> {
        let link = self.current().map_err(ForkError::Unknown)?;
        if !link.can_fork_conversation() {
            return Err(ForkError::Refused("update yori on that machine to fork a conversation".into()));
        }
        let id = self.id();
        let request = ClientMsg::ForkConversation { id, terminal, cols: size.cols, rows: size.rows, keep };
        match link.ask(id, request).await {
            Ok(ServerMsg::ForkCreated { session, terminal, .. }) if session != 0 && terminal != 0 => Ok(Started {
                session: SessionId::new(proto::id_address(session)),
                terminal: crate::TerminalId::new(proto::id_address(terminal)),
            }),
            Ok(ServerMsg::ForkUncertain { .. }) => {
                Err(ForkError::Unknown(Error::NotAnswered("the machine could not confirm the fork outcome".into())))
            }
            Ok(_) => Err(ForkError::Unknown(Error::NotAnswered("the daemon did not confirm exact fork IDs".into()))),
            Err(Error::Refused(reason)) => Err(ForkError::Refused(reason)),
            Err(error) => Err(ForkError::Unknown(self.after_close(error))),
        }
    }

    async fn started(&self, answer: ServerMsg) -> Result<Started, Error> {
        let ServerMsg::Created { terminal: address, .. } = answer else {
            return Err(Error::NotAnswered("the daemon didn't say it started the terminal".into()));
        };
        // Its listing comes as an event, apart from the answer.
        let mut started = None;
        self.until_listed(LISTED_WAIT, |s| {
            started = at_address(s, &address).map(|(s, t)| Started { session: s.id.clone(), terminal: t.id.clone() });
            started.is_some()
        })
        .await;
        started.ok_or_else(|| Error::Refused(format!("the daemon started {address} but never listed it")))
    }

    /// End `terminal`'s program; once the list says it ended.
    pub async fn end(&self, terminal: &str) -> Result<(), Error> {
        self.ask(|id| ClientMsg::Kill { id, terminal: terminal.into() }).await?;
        self.until_ended(terminal).await
    }

    /// Once the list says `terminal`'s program ended (exited, lost, or gone
    /// from the list), after its daemon took an end: so what follows, a
    /// `Remove` say, finds it ended. Refused if it still runs [`END_WAIT`]
    /// after.
    pub(super) async fn until_ended(&self, terminal: &str) -> Result<(), Error> {
        let ended = self
            .until_listed(END_WAIT, |s| {
                find(s, terminal).is_none_or(|t| {
                    matches!(t.state, TerminalState::Exited { .. } | TerminalState::Lost | TerminalState::LostKept)
                })
            })
            .await;
        if ended {
            Ok(())
        } else {
            Err(Error::Refused(format!("{terminal} is still running {} s after it was ended", END_WAIT.as_secs())))
        }
    }

    /// Remove an exited `terminal`; once the list no longer has it.
    pub async fn remove(&self, terminal: &str) -> Result<(), Error> {
        self.ask(|id| ClientMsg::Remove { id, terminal: terminal.into() }).await?;
        self.until_listed(LISTED_WAIT, |s| find(s, terminal).is_none()).await;
        Ok(())
    }

    /// Keep `terminal`, or not; once the list says so.
    pub async fn keep(&self, terminal: &str, keep: bool) -> Result<(), Error> {
        self.ask(|id| ClientMsg::Keep { id, terminal: terminal.into(), keep }).await?;
        self.until_listed(LISTED_WAIT, |s| find(s, terminal).is_none_or(|t| t.keep == keep)).await;
        Ok(())
    }

    /// `MovePrivate`, only to a daemon that offers it: one
    /// that doesn't is refused here, saying so, with nothing sent. The new
    /// session, once the list has it.
    pub async fn move_to_private(&self, terminal: &str) -> Result<SessionId, Error> {
        if !self.can(Feature::PrivateMove) {
            return Err(Error::NotAnswered(
                "that machine's yori is older: it can't move a terminal to a private session (update it)".into(),
            ));
        }
        let ServerMsg::MovedPrivate { session, .. } =
            self.ask(|id| ClientMsg::MovePrivate { id, terminal: terminal.into() }).await?
        else {
            return Err(Error::NotAnswered("the daemon didn't say where it moved it".into()));
        };
        let session = SessionId::new(proto::id_address(session));
        self.until_listed(LISTED_WAIT, |s| s.iter().any(|x| x.id == session)).await;
        Ok(session)
    }

    /// Leave `session`: every attachment there ends.
    pub async fn leave(&self, session: &str) -> Result<(), Error> {
        self.ask(|id| ClientMsg::Leave { id, session: session.into() }).await.map(|_| ())
    }

    /// Leave `session` for good, giving up this key's role there.
    pub async fn leave_for_good(&self, session: &str) -> Result<(), Error> {
        self.ask(|id| ClientMsg::LeaveForGood { id, session: session.into() }).await.map(|_| ())
    }
}
