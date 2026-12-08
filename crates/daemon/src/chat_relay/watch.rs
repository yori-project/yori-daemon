//! A watch of a session's chat: on a channel of its own,
//! the chat as it is, then what is held for the watching device as it is
//! taken, and the chat's status whenever it changes. It ends, saying why,
//! when the connection's role in the session is taken away (so delivery
//! stops at once), the session ends, or the machine's own device key
//! changes under a watch on its socket; closing the channel ends it too.

use super::requests::Asker;
use super::{ChatRelays, Look, Woken};
use crate::{Conn, Credit, Daemon, Grant, Lane};
use anyhow::{Context as _, Result};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Weak};
use tokio::sync::{mpsc, watch as told};
use yori_proto::{Again, ChatEnd, ChatRefusal, ServerMsg};

/// One watch: whose it is, and where it tells.
struct Watch {
    daemon: Weak<Daemon>,
    asker: Asker,
    /// The connection's grant: read each time, since it changes live.
    grant: Grant,
    out: mpsc::Sender<(u16, ServerMsg)>,
    channel: u16,
}

impl Daemon {
    /// `ChatWatch`: answered `ChatWatching` on a new channel, where what is
    /// held for this connection's device and the chat's news follow.
    pub(crate) async fn chat_watch(&self, conn: &Conn, id: u64, session: &str) -> Result<()> {
        let asker = match self.chat_asker(conn, session)? {
            Ok(asker) => asker,
            Err(refusal) => {
                conn.out.send((0, ServerMsg::ChatRefused { id, refusal })).await?;
                return Ok(());
            }
        };
        conn.free_channel()?;
        // Subscribed before the first look, no change after it is missed;
        // and the session asked again after, so one that ended as it was
        // asked for is never watched.
        let lives = || self.session_lives(asker.session);
        let Some(mut changes) = self.chat_relays.changes_if(asker.session, lives) else {
            conn.out.send((0, ServerMsg::ChatRefused { id, refusal: ChatRefusal::NoSession })).await?;
            return Ok(());
        };
        let woken = *changes.borrow_and_update();
        let Some(first) = looked(&self.chat_relays, asker, 0).await? else {
            conn.out.send((0, ServerMsg::ChatRefused { id, refusal: ChatRefusal::NoSession })).await?;
            return Ok(());
        };
        let (daemon, grant, out) = (self.me.clone(), conn.grant.clone(), conn.out.clone());
        let (status, session, held) = (first.status.clone(), asker.session, first.held);
        let task = move |channel| -> Pin<Box<dyn Future<Output = ()> + Send>> {
            let watch = Watch { daemon, asker, grant, out, channel };
            Box::pin(async move { watch.run(first, changes, woken).await })
        };
        self.open_lane(conn, Credit::new(), Lane::Chat, ServerMsg::ChatWatching { id, status, session, held }, task)
            .await?;
        Ok(())
    }

    /// A connection the daemon closed (its key trusted no more), once
    /// nothing it sends is read. A member's roles go, and each of its chat
    /// watches is let say so (`ChatEnded`) for a moment at most, so its
    /// client hears why its chat ended, never only its connection ending.
    /// An owner's device has a role in every session, which none of its
    /// watches sees go: they are stopped, saying nothing. Either way none
    /// sends anything after this, so the reason it is told next is the
    /// last thing it is sent.
    pub(crate) async fn chat_watches_end(&self, conn: &Conn) {
        let Grant::Sessions(grants) = &conn.grant else {
            return conn.stop_chat_watches().await;
        };
        for session in conn.grant.roles().unwrap_or_default().into_keys() {
            grants.take(session);
            self.chat_relays.woke(session);
        }
        conn.end_chat_watches(crate::flush_wait()).await;
    }

    pub(super) fn session_lives(&self, session: u64) -> bool {
        self.sessions.lock().unwrap().get(session).is_some()
    }

    /// Why a watch of `asker`'s with `grant` is over now, if it is.
    fn chat_watch_ended(&self, asker: &Asker, grant: &Grant) -> Option<ChatEnd> {
        if !self.session_lives(asker.session) {
            return Some(ChatEnd::SessionEnded);
        }
        if grant.role_in(asker.session).is_none() {
            return Some(ChatEnd::NoRole);
        }
        let own = self.identity.device_key().ok().map(|key| *key.public().as_bytes());
        (asker.this_machine && own != Some(asker.device)).then_some(ChatEnd::NewKey)
    }
}

impl Watch {
    /// Send what `first` saw, then look again at each change until the
    /// watch ends or its channel closes (this task is dropped with it).
    async fn run(self, first: Look, mut changes: told::Receiver<Woken>, woken: Woken) {
        let mut told = first.status.clone();
        let mut sent = Sent { chat: chat_of(&first), order: 0, again: woken };
        let mut look = first;
        loop {
            if look.status != told {
                told = look.status.clone();
                if !self.tell(ServerMsg::ChatNews(look.status)).await {
                    return;
                }
            }
            for item in look.items {
                sent.order = item.order;
                if !self.tell(ServerMsg::ChatItem(item)).await {
                    return;
                }
            }
            let now = *changes.borrow();
            if !self.tell_again(now, &mut sent.again).await {
                return;
            }
            look = match self.next_look(&mut changes, &mut sent).await {
                Some(look) => look,
                None => return,
            };
        }
    }

    /// The chat at its next change; `None` once the watch is over.
    async fn next_look(&self, changes: &mut told::Receiver<Woken>, sent: &mut Sent) -> Option<Look> {
        loop {
            // What it waits on goes with the session: it ended.
            let session_gone = changes.changed().await.is_err();
            let daemon = self.daemon.upgrade()?;
            let ended = daemon.chat_watch_ended(&self.asker, &self.grant);
            if let Some(end) = ended.or(session_gone.then_some(ChatEnd::SessionEnded)) {
                self.tell(ServerMsg::ChatEnded(end)).await;
                return None;
            }
            // A look that fails (the daemon is restarting) is tried at the next change.
            let look = match looked(&daemon.chat_relays, self.asker, sent.order).await {
                Ok(Some(look)) => look,
                Ok(None) => return self.session_ended().await,
                Err(_) => continue,
            };
            if chat_of(&look) == sent.chat {
                return Some(look);
            }
            // A chat opened afresh counts its items from 1: what was sent
            // of the one before says nothing of it.
            *sent = Sent { chat: chat_of(&look), order: 0, again: sent.again };
            match looked(&daemon.chat_relays, self.asker, 0).await {
                Ok(Some(look)) => return Some(look),
                Ok(None) => return self.session_ended().await,
                Err(_) => {}
            }
        }
    }

    /// The session ended as the watch looked: told so, and over.
    async fn session_ended(&self) -> Option<Look> {
        self.tell(ServerMsg::ChatEnded(ChatEnd::SessionEnded)).await;
        None
    }

    /// Tell each `ChatAgain` that `now` has and `told` hasn't: whether the
    /// watch goes on.
    async fn tell_again(&self, now: Woken, told: &mut Woken) -> bool {
        let kinds = [
            (now.kept_again, &mut told.kept_again, Again::Kept),
            (now.unsealed, &mut told.unsealed, Again::Unsealed),
            (now.room_again, &mut told.room_again, Again::Room),
        ];
        for (now, told, again) in kinds {
            if now != *told {
                *told = now;
                if !self.tell(ServerMsg::ChatAgain(again)).await {
                    return false;
                }
            }
        }
        true
    }

    /// Whether `msg` was handed to the connection's writer.
    async fn tell(&self, msg: ServerMsg) -> bool {
        self.out.send((self.channel, msg)).await.is_ok()
    }
}

/// The chat a watch has sent items of, and the order of the last one: a
/// session's chat opened afresh counts from 1 again, under an id of its
/// own.
struct Sent {
    chat: Option<bytes::Bytes>,
    order: u64,
    /// How many times its devices were told `ChatAgain`, of each kind, as
    /// last told on this watch.
    again: Woken,
}

/// The id of the session's chat `look` tells of, if it has one.
fn chat_of(look: &Look) -> Option<bytes::Bytes> {
    look.status.open().map(|chat| chat.id.clone())
}

/// The chat for `asker` now, off the async threads (the relay may be
/// writing); `None` once its session ended.
async fn looked(relays: &Arc<ChatRelays>, asker: Asker, after: u64) -> Result<Option<Look>> {
    let relays = relays.clone();
    tokio::task::spawn_blocking(move || relays.look(asker.session, &asker.device, after))
        .await
        .context("looking at a chat")?
}
