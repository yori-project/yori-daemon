//! The protocol's chat requests, decided here: who may
//! ask is the connection's grant, and which device it is the key its
//! transport proved, never anything a message says (D3, D18).
//!
//! Anyone with a role in the session may ask, Viewers too; one
//! without is refused as for a session that doesn't exist. A call from
//! inside a terminal acts as its starter, and may use chat
//! only when that is this machine's own user: this machine holds no
//! other starter's chat keys, and what is held for their device is theirs
//! to take. Whether a call came from inside a terminal is the
//! connection's own fact, true of a terminal since removed too.

use super::{Answer, ChatRelays, SessionNow};
use crate::grant::{MadeFrom, Peer};
use crate::{Conn, Daemon};
use anyhow::{Result, anyhow, bail};
use bytes::Bytes;
use yori_proto::{CHAT_SINCE, CannotFollow, ChatDevice, ChatPost, ChatRefusal, ClientMsg, ServerMsg, parse_id};

/// What a chat request asks of a session's chat.
enum Ask {
    Open(Bytes),
    Post(ChatPost),
    GiveKeyPackages(Vec<Bytes>),
    TakeKeyPackage(ChatDevice),
    /// Of the chat with this id.
    Taken(Bytes, u64),
    /// Of the chat with this id: read through.
    Read(Bytes, u64),
    /// Of the chat with this id, at this epoch, and why.
    CannotFollow(Bytes, u64, CannotFollow),
    /// The session's chat, stuck.
    Drop,
}

/// Who asks: the device a connection is in a session's chat.
#[derive(Clone, Copy)]
pub(super) struct Asker {
    pub session: u64,
    pub device: ChatDevice,
    /// The connection is on this machine's own socket: the device is the
    /// machine's own, for as long as its device key is the same.
    pub this_machine: bool,
}

impl Daemon {
    /// A chat request of `conn`'s (any but `ChatWatch`): its answer.
    pub(crate) async fn chat_request(&self, conn: &Conn, request: ClientMsg) -> Result<ServerMsg> {
        let (id, session, ask) = match request {
            ClientMsg::ChatOpen { id, session, public_state } => (id, session, Ask::Open(public_state)),
            ClientMsg::ChatPost { id, session, post } => (id, session, Ask::Post(post)),
            ClientMsg::ChatKeyPackages { id, session, packages } => (id, session, Ask::GiveKeyPackages(packages)),
            ClientMsg::ChatKeyPackage { id, session, device } => (id, session, Ask::TakeKeyPackage(device)),
            ClientMsg::ChatTaken { id, session, chat, through } => (id, session, Ask::Taken(chat, through)),
            ClientMsg::ChatCannotFollow { id, session, chat, epoch, why } => {
                (id, session, Ask::CannotFollow(chat, epoch, why))
            }
            ClientMsg::ChatDrop { id, session } => (id, session, Ask::Drop),
            ClientMsg::ChatRead { id, session, chat, through } => (id, session, Ask::Read(chat, through)),
            other => bail!("{other:?} is no chat request"),
        };
        let asker = match self.chat_asker(conn, &session)? {
            Ok(asker) => asker,
            Err(refusal) => return Ok(ServerMsg::ChatRefused { id, refusal }),
        };
        let relays = self.chat_relays.clone();
        let answered = tokio::task::spawn_blocking(move || answer(&relays, id, asker, ask));
        Ok(match answered.await?? {
            Ok(answer) => answer,
            Err(refusal) => ServerMsg::ChatRefused { id, refusal },
        })
    }

    /// The session `name` names, which `conn` has a role in, and the
    /// device `conn` is in its chat.
    pub(super) fn chat_asker(&self, conn: &Conn, name: &str) -> Result<Result<Asker, ChatRefusal>> {
        // Its answers are never sent to an older client: nothing is done
        // for one that couldn't be told.
        if conn.version < CHAT_SINCE {
            bail!("chat needs a client that speaks protocol {CHAT_SINCE} or later");
        }
        // No role in a session of that name: it ended, the role went, or
        // there never was one, told as one value. A session that lives but
        // lists no terminal now (its holders not answering yet after a
        // restart) is still there, and so is its chat; so is one named by
        // its id that this daemon doesn't hold but may be there, whose
        // chat waits.
        let Some(session) = self.chat_session(conn, name) else { return Ok(Err(ChatRefusal::NoSession)) };
        Ok(match (conn.peer, conn.caller) {
            (Peer::ThisMachine, _) => {
                let key = self.identity.device_key().map_err(|why| anyhow!("{why}"))?;
                Ok(Asker { session, device: *key.public().as_bytes(), this_machine: true })
            }
            (Peer::Key { .. }, MadeFrom::Terminal(_)) => Err(ChatRefusal::NotThisHome),
            (Peer::Key { key, .. }, MadeFrom::Outside) => {
                Ok(Asker { session, device: *key.as_bytes(), this_machine: false })
            }
        })
    }
}

impl Daemon {
    /// The id of the session `name` names, if it exists, or may (named by
    /// its id, not held here, and not known to have ended), and `conn` has
    /// a role in it.
    fn chat_session(&self, conn: &Conn, name: &str) -> Option<u64> {
        let held = self.sessions.lock().unwrap().existing(name, |id| conn.grant.sees(id)).map(|s| s.id);
        let id = held.or_else(|| parse_id(name).filter(|id| self.may_be_there_with_a_chat(*id)))?;
        conn.grant.role_in(id).map(|_| id)
    }

    /// Session `id`, which this daemon doesn't hold, may be there, and
    /// this machine keeps a chat of it: only a chat kept is waited for.
    /// So what the relay keeps for watches of such a session (its wakes,
    /// and since when its chat waits) is bounded by the chats on disk,
    /// however many ids an owner, who has a role in any, asks for.
    fn may_be_there_with_a_chat(&self, id: u64) -> bool {
        self.chat_session_now(id) != SessionNow::Ended && self.chat_relays.keeps(id)
    }
}

/// What the chat relay answers `ask` of `asker`.
fn answer(relays: &ChatRelays, id: u64, asker: Asker, ask: Ask) -> Answer<ServerMsg> {
    let Asker { session, device, .. } = asker;
    let done = |()| ServerMsg::Done { id };
    Ok(match ask {
        Ask::Open(public_state) => relays.open(session, device, &public_state)?.map(done),
        Ask::Post(post) => relays.post(session, &device, post)?.map(|posted| ServerMsg::ChatPosted {
            id,
            order: posted.order,
            at: posted.at,
        }),
        Ask::GiveKeyPackages(packages) => relays.give_key_packages(session, device, packages)?.map(done),
        Ask::TakeKeyPackage(of) => {
            relays.take_key_package(session, &device, &of)?.map(|package| ServerMsg::ChatKeyPackage { id, package })
        }
        Ask::Taken(chat, through) => relays.taken(session, &device, &chat, through)?.map(done),
        Ask::Read(chat, through) => relays.read(session, &device, &chat, through)?.map(done),
        Ask::CannotFollow(chat, epoch, why) => relays.cannot_follow(session, &device, &chat, (epoch, why))?.map(done),
        Ask::Drop => relays.drop_stuck(session, &device)?.map(done),
    })
}
