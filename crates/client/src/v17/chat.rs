//! Chat in a session: the chat requests and their
//! answers on channel 0, and a chat's watch on a channel of its own,
//! asked only of a daemon that says `"chat"` (protocol 39).
//!
//! The watch outlives a connection, as a watch of the machines nearby
//! does: when the one it was asked on ends it says the machine is away,
//! and it is asked again once the machine answers, when everything the
//! device hadn't said it took comes again.

use super::chat_wire::{again_of, end_of, item_of, refusal_of, status_of, wire_post, wire_why};
use super::link::{Link, Route, Waiter};
use super::{Core, Way};
use crate::chat::{CannotFollow, End, Event, Post, Posted, Refusal, Status};
use crate::{Error, Feature, MachineState, SessionId};
use bytes::Bytes;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};
use yori_proto::{self as proto, ClientMsg, ServerMsg};

/// What a daemon from before chat is said to lack: it is never asked.
const TOO_OLD: &str = "that machine's yori is too old for chat: update it";

/// A chat request's answer: done, or how the daemon refused it.
type Answered<T> = Result<Result<T, Refusal>, Error>;

/// A watch's channel, just opened.
pub(crate) struct Opening {
    channel: u16,
    status: Status,
    session: SessionId,
    held: u64,
    inbox: mpsc::UnboundedReceiver<ServerMsg>,
}

/// Why a watch wasn't opened.
pub(crate) enum NotOpened {
    Refused(Refusal),
    Failed(Error),
}

pub(crate) type OpeningReply = oneshot::Sender<Result<Opening, NotOpened>>;

impl Core {
    /// `ChatOpen`.
    pub async fn open_chat(&self, session: &str, public_state: Vec<u8>) -> Answered<()> {
        let (session, public_state) = (session.to_string(), public_state.into());
        done(self.ask_chat(|id| ClientMsg::ChatOpen { id, session, public_state }).await?)
    }

    /// `ChatPost`.
    pub async fn post_chat(&self, session: &str, post: Post) -> Answered<Posted> {
        let (session, post) = (session.to_string(), wire_post(post));
        match self.ask_chat(|id| ClientMsg::ChatPost { id, session, post }).await? {
            ServerMsg::ChatPosted { order, at, .. } => Ok(Ok(Posted { order, at })),
            other => refused(other),
        }
    }

    /// `ChatKeyPackages`.
    pub async fn give_chat_key_packages(&self, session: &str, packages: Vec<Vec<u8>>) -> Answered<()> {
        let session = session.to_string();
        let packages = packages.into_iter().map(Into::into).collect();
        done(self.ask_chat(|id| ClientMsg::ChatKeyPackages { id, session, packages }).await?)
    }

    /// `ChatKeyPackage`.
    pub async fn chat_key_package(&self, session: &str, device: [u8; 32]) -> Answered<Vec<u8>> {
        let session = session.to_string();
        match self.ask_chat(|id| ClientMsg::ChatKeyPackage { id, session, device }).await? {
            ServerMsg::ChatKeyPackage { package, .. } => Ok(Ok(package.to_vec())),
            other => refused(other),
        }
    }

    /// `ChatTaken`.
    pub async fn chat_taken(&self, session: &str, chat: &[u8], through: u64) -> Answered<()> {
        let (session, chat) = (session.to_string(), Bytes::copy_from_slice(chat));
        done(self.ask_chat(|id| ClientMsg::ChatTaken { id, session, chat, through }).await?)
    }

    /// `ChatRead`.
    pub async fn chat_read(&self, session: &str, chat: &[u8], through: u64) -> Answered<()> {
        let (session, chat) = (session.to_string(), Bytes::copy_from_slice(chat));
        done(self.ask_chat(|id| ClientMsg::ChatRead { id, session, chat, through }).await?)
    }

    /// `ChatCannotFollow`.
    pub async fn chat_cannot_follow(
        &self,
        session: &str,
        chat: &[u8],
        (epoch, why): (u64, CannotFollow),
    ) -> Answered<()> {
        let (session, chat, why) = (session.to_string(), Bytes::copy_from_slice(chat), wire_why(why));
        done(self.ask_chat(|id| ClientMsg::ChatCannotFollow { id, session, chat, epoch, why }).await?)
    }

    /// `ChatDrop`.
    pub async fn drop_chat(&self, session: &str) -> Answered<()> {
        let session = session.to_string();
        done(self.ask_chat(|id| ClientMsg::ChatDrop { id, session }).await?)
    }

    async fn ask_chat(&self, msg: impl FnOnce(u64) -> ClientMsg) -> Result<ServerMsg, Error> {
        self.needs_chat()?;
        self.ask(msg).await
    }

    pub(crate) fn needs_chat(&self) -> Result<(), Error> {
        if self.can(Feature::Chat) { Ok(()) } else { Err(Error::NotAnswered(TOO_OLD.into())) }
    }

    /// The home this client is of: where its chat folder is.
    pub(crate) fn chat_home(&self) -> &std::path::Path {
        self.daemon.home()
    }

    /// The device key of the machine this client reaches, as it knows it:
    /// this home's own on its socket (read again each time: `yori key
    /// --new` changes it), the one it dials another machine by otherwise.
    pub(crate) fn machine_key(&self) -> Result<[u8; 32], Error> {
        match &self.way {
            Way::Local => {
                let key = yori_net::key::load(self.daemon.home()).map_err(|e| Error::NotAnswered(format!("{e:#}")))?;
                Ok(*key.public().as_bytes())
            }
            Way::Remote(remote) => Ok(*remote.key.as_bytes()),
        }
    }

    /// `ChatWatch` on `link`: the watch's channel.
    async fn watch_chat(&self, link: &Arc<Link>, session: &str) -> Result<Opening, NotOpened> {
        let id = self.id();
        let (reply, answer) = oneshot::channel();
        link.waiting.lock().unwrap().insert(id, Waiter::Chat { reply });
        if let Err(e) = link.send(0, &ClientMsg::ChatWatch { id, session: session.to_string() }).await {
            link.waiting.lock().unwrap().remove(&id);
            return Err(NotOpened::Failed(e));
        }
        answer.await.map_err(|_| NotOpened::Failed(Error::Disconnected))?
    }
}

/// A `ChatWatch` was answered on channel 0: refused.
pub(super) fn not_opened(reply: OpeningReply, msg: ServerMsg) {
    let why = match msg {
        ServerMsg::ChatRefused { refusal, .. } => NotOpened::Refused(refusal_of(refusal)),
        ServerMsg::Error { message, .. } => NotOpened::Failed(Error::Refused(message)),
        _ => NotOpened::Failed(Error::NotAnswered("the daemon answered a chat's watch on channel 0".into())),
    };
    let _ = reply.send(Err(why));
}

/// `msg` on `channel` opens a chat's watch: routed from now on. Whether
/// it did.
pub(super) fn opened(link: &Arc<Link>, channel: u16, msg: &ServerMsg) -> bool {
    let ServerMsg::ChatWatching { id, status, session, held } = msg else { return false };
    let waiter = link.waiting.lock().unwrap().remove(id);
    let Some(Waiter::Chat { reply }) = waiter else { return true };
    let (tx, inbox) = mpsc::unbounded_channel();
    let key = watch_key(channel);
    link.routes.lock().unwrap().insert(channel, Route { key: key.clone(), tx });
    if reply
        .send(Ok(Opening {
            channel,
            status: status_of(status.clone()),
            session: SessionId::new(proto::id_address(*session)),
            held: *held,
            inbox,
        }))
        .is_err()
    {
        // Nobody waits for it any more: close it again.
        link.mark_closing(&key);
        link.close_soon(channel);
    }
    true
}

fn watch_key(channel: u16) -> String {
    format!("chat on channel {channel}")
}

/// A watch's task: ask the daemon to watch `session`'s chat, pass on what
/// it tells, and ask again from the next connection when one ends, until
/// the watch is dropped (`events` closes: its channel is closed first) or
/// it ends (said, then nothing more).
pub(crate) async fn run(core: Arc<Core>, session: String, events: mpsc::Sender<Event>) {
    let mut old: Option<Arc<Link>> = None;
    let mut asking = Asking::of(session);
    loop {
        let asked = tokio::select! {
            asked = ask(&core, &asking, &mut old) => asked,
            () = events.closed() => return,
        };
        let (link, opening) = match asked {
            Ok(opened) => opened,
            Err(end) => {
                let _ = events.send(Event::Ended(end)).await;
                return;
            }
        };
        // Asked again by the id the machine resolved it to, never by the
        // caller's spelling, which after a rename could name another.
        asking = Asking::ById(opening.session.as_str().to_string());
        match pass_on(&link, opening, &events).await {
            Passing::ConnectionEnded => {}
            Passing::Over => return,
        }
        if events.send(Event::Away).await.is_err() {
            return;
        }
        old = Some(link);
    }
}

/// How passing one connection's watch on came to stop.
enum Passing {
    /// The connection ended: the watch is asked for again on the next.
    ConnectionEnded,
    /// The watch ended, or nobody reads it any more.
    Over,
}

/// Pass on what the watch on `link` tells, until it ends.
async fn pass_on(link: &Arc<Link>, mut opening: Opening, events: &mpsc::Sender<Event>) -> Passing {
    let key = watch_key(opening.channel);
    let mut event = Some(Event::Watching { session: opening.session, status: opening.status, held: opening.held });
    loop {
        if let Some(event) = event.take() {
            let over = matches!(event, Event::Ended(_));
            if events.send(event).await.is_err() || over {
                link.close(opening.channel, &key).await;
                return Passing::Over;
            }
        }
        let msg = tokio::select! {
            msg = opening.inbox.recv() => msg,
            () = events.closed() => {
                link.close(opening.channel, &key).await;
                return Passing::Over;
            }
        };
        event = match msg {
            Some(ServerMsg::ChatItem(item)) => Some(Event::Item(item_of(item))),
            Some(ServerMsg::ChatNews(status)) => Some(Event::News(status_of(status))),
            Some(ServerMsg::ChatEnded(end)) => Some(Event::Ended(end_of(end))),
            Some(ServerMsg::ChatAgain(again)) => Some(Event::Again(again_of(again))),
            Some(_) => None,
            None => return Passing::ConnectionEnded,
        };
    }
}

/// How a watch names its session as it is asked.
enum Asking {
    /// As the caller gave it, before the machine answered.
    ByName(String),
    /// By the session's id (`#<id>`): as the caller gave it, or as the
    /// machine resolved it once it answered.
    ById(String),
}

impl Asking {
    /// As the caller gave `session`: by its id when it is one, so a
    /// `NoSession` for it means that session, whose end went untold while
    /// this home was away.
    fn of(session: String) -> Asking {
        match yori_proto::parse_id(&session) {
            Some(_) => Asking::ById(session),
            None => Asking::ByName(session),
        }
    }
}

/// Ask the daemon to watch: on the connection now, or (after `old` ended,
/// or with none yet) the next one, and the one after while each ends
/// first. Why not, when the daemon refuses or the client has gone.
async fn ask(core: &Arc<Core>, asking: &Asking, old: &mut Option<Arc<Link>>) -> Result<(Arc<Link>, Opening), End> {
    let session = match asking {
        Asking::ByName(session) | Asking::ById(session) => session,
    };
    loop {
        let link = match (old.as_ref(), core.current()) {
            (None, Ok(now)) => now,
            (old, _) => next_link(core, old).await?,
        };
        match core.watch_chat(&link, session).await {
            Ok(opening) => return Ok((link, opening)),
            // That connection ended too: the next one after it.
            Err(NotOpened::Failed(Error::Disconnected)) => *old = Some(link),
            Err(NotOpened::Failed(why)) => return Err(End::Failed(why)),
            Err(NotOpened::Refused(Refusal::NoSession)) if matches!(asking, Asking::ById(_)) => {
                return Err(End::NoSession);
            }
            Err(NotOpened::Refused(refusal)) => return Err(End::Refused(refusal)),
        }
    }
}

/// The next connection that isn't `old`, or why there is none: the
/// client is gone, or the machine refused this home's key, so it is
/// dialed no more and the watch can never be asked again (it says so in
/// the words an attachment ends with).
async fn next_link(core: &Arc<Core>, old: Option<&Arc<Link>>) -> Result<Arc<Link>, End> {
    let mut state = core.state();
    tokio::select! {
        link = core.next_link(old) => link.ok_or(End::Failed(Error::Closed)),
        refused = state.wait_for(|now| matches!(now, MachineState::NotTrusted { .. })) => {
            let why = match refused.as_deref() {
                Ok(MachineState::NotTrusted { why }) => core.removed().unwrap_or_else(|| why.clone()),
                _ => return Err(End::Failed(Error::Closed)),
            };
            Err(End::CutOff { why })
        }
    }
}

fn done(answer: ServerMsg) -> Answered<()> {
    match answer {
        ServerMsg::Done { .. } => Ok(Ok(())),
        other => refused(other),
    }
}

fn refused<T>(answer: ServerMsg) -> Answered<T> {
    match answer {
        ServerMsg::ChatRefused { refusal, .. } => Ok(Err(refusal_of(refusal))),
        other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
    }
}
