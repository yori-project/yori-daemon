//! Chat in a session, each way: the chat requests and their answers on
//! channel 0, and what a chat's watch tells on its own channel. A device
//! is its whole key, checked to be 32 bytes where it arrives; the chat's
//! status ([`super::chat_status`]) and why a request was refused
//! ([`super::chat_refusal`]) are read in modules of their own.

use super::areas::{Area, Taken};
use super::chat_refusal::{refusal_of, wire_refusal};
use super::chat_status::{device_of, status_of, wire_status};
use super::checked::required;
use crate::wire::yori::client::m1 as wire;
use crate::{Again, CannotFollow, ChatEnd, ChatItem, ChatPassed, ChatPost, ClientMsg, ServerMsg};
use anyhow::{Result, bail};
use bytes::Bytes;
use wire::chat_cannot_follow::Why;
use wire::chat_post::post::What as Posted;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

pub(super) const AREA: Area = Area {
    answered: too_many_key_packages,
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries {
        requests: &[
            "ChatWatch",
            "ChatOpen",
            "ChatPost",
            "ChatKeyPackages",
            "ChatKeyPackage",
            "ChatTaken",
            "ChatCannotFollow",
            "ChatDrop",
            "ChatRead",
        ],
        to_clients: &[
            "ChatWatching",
            "ChatItem",
            "ChatNews",
            "ChatEnded",
            "ChatPosted",
            "ChatKeyPackage",
            "ChatRefused",
            "ChatAgain",
        ],
    },
    ..Area::BARE
};

/// Key packages past the most a device may give, refused as the chat
/// relay refuses them, before any is read.
fn too_many_key_packages(id: u64, case: &ToDaemon) -> Option<ServerMsg> {
    let ToDaemon::ChatKeyPackages(given) = case else { return None };
    let refusal = crate::chat::too_many_key_packages(given.packages.len())?;
    Some(ServerMsg::ChatRefused { id, refusal })
}

/// A chat request, read: those about the session's chat itself
/// (watching, opening or dropping it, and its key packages) here, those
/// about its items in [`asked_of_items`].
fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let read = match case {
        ToDaemon::ChatWatch(w) => Ok(ClientMsg::ChatWatch { id, session: w.session }),
        ToDaemon::ChatOpen(o) => {
            Ok(ClientMsg::ChatOpen { id, session: o.session, public_state: Bytes::from(o.public_state) })
        }
        ToDaemon::ChatDrop(d) => Ok(ClientMsg::ChatDrop { id, session: d.session }),
        ToDaemon::ChatKeyPackages(k) => {
            let packages = k.packages.into_iter().map(Bytes::from).collect();
            Ok(ClientMsg::ChatKeyPackages { id, session: k.session, packages })
        }
        ToDaemon::ChatKeyPackage(k) => {
            device_of(k.device).map(|device| ClientMsg::ChatKeyPackage { id, session: k.session, device })
        }
        other => return asked_of_items(id, other),
    };
    Taken::Mine(read)
}

/// A request about the chat's items: posting one, saying what this device
/// took or its person read, and that it can't follow them.
fn asked_of_items(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let read = match case {
        ToDaemon::ChatPost(p) => required("the post", p.post).and_then(post_of).map(|post| ClientMsg::ChatPost {
            id,
            session: p.session,
            post,
        }),
        ToDaemon::ChatTaken(t) => {
            Ok(ClientMsg::ChatTaken { id, session: t.session, chat: Bytes::from(t.chat), through: t.through })
        }
        ToDaemon::ChatRead(r) => {
            Ok(ClientMsg::ChatRead { id, session: r.session, chat: Bytes::from(r.chat), through: r.through })
        }
        ToDaemon::ChatCannotFollow(c) => cannot_follow_of(c.why).map(|why| ClientMsg::ChatCannotFollow {
            id,
            session: c.session,
            chat: Bytes::from(c.chat),
            epoch: c.epoch,
            why,
        }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

/// A post: a case this build doesn't know (a later release's) refuses it.
fn post_of(post: wire::chat_post::Post) -> Result<ChatPost> {
    Ok(match required("what is posted", post.what)? {
        Posted::ToChat(bytes) => ChatPost::ToChat(Bytes::from(bytes)),
        Posted::Add(add) => ChatPost::Add { commit: Bytes::from(add.commit), welcome: Bytes::from(add.welcome) },
        Posted::History(h) => ChatPost::History { to: device_of(h.to)?, piece: Bytes::from(h.piece) },
    })
}

/// Why a device can't follow: a number this build doesn't know refuses
/// the report, since the chat relay acts on each reason.
fn cannot_follow_of(number: i32) -> Result<CannotFollow> {
    match Why::try_from(number) {
        Ok(Why::Commit) => Ok(CannotFollow::Commit),
        Ok(Why::Missed) => Ok(CannotFollow::Missed),
        Ok(Why::NoState) => Ok(CannotFollow::NoState),
        Ok(Why::Welcome) => Ok(CannotFollow::Welcome),
        Ok(Why::Unspecified) => bail!("why it can't follow is missing"),
        Err(_) => bail!("can't follow for reason {number}, which this release doesn't know"),
    }
}

fn wire_cannot_follow(why: CannotFollow) -> Why {
    match why {
        CannotFollow::Commit => Why::Commit,
        CannotFollow::Missed => Why::Missed,
        CannotFollow::NoState => Why::NoState,
        CannotFollow::Welcome => Why::Welcome,
    }
}

/// A chat request, said: those about its items in [`ask_of_items`].
fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::ChatWatch { session, .. } => ToDaemon::ChatWatch(wire::ChatWatch { session: session.clone() }),
        ClientMsg::ChatOpen { session, public_state, .. } => {
            ToDaemon::ChatOpen(wire::ChatOpen { session: session.clone(), public_state: public_state.to_vec() })
        }
        ClientMsg::ChatDrop { session, .. } => ToDaemon::ChatDrop(wire::ChatDrop { session: session.clone() }),
        ClientMsg::ChatKeyPackages { session, packages, .. } => ToDaemon::ChatKeyPackages(wire::ChatKeyPackages {
            session: session.clone(),
            packages: packages.iter().map(|p| p.to_vec()).collect(),
        }),
        ClientMsg::ChatKeyPackage { session, device, .. } => {
            ToDaemon::ChatKeyPackage(wire::ChatKeyPackage { session: session.clone(), device: device.to_vec() })
        }
        other => return ask_of_items(other),
    })
}

/// A request about the chat's items, said.
fn ask_of_items(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::ChatPost { session, post, .. } => {
            ToDaemon::ChatPost(wire::ChatPost { session: session.clone(), post: Some(wire_post(post)) })
        }
        ClientMsg::ChatTaken { session, chat, through, .. } => {
            ToDaemon::ChatTaken(wire::ChatTaken { session: session.clone(), chat: chat.to_vec(), through: *through })
        }
        ClientMsg::ChatRead { session, chat, through, .. } => {
            ToDaemon::ChatRead(wire::ChatRead { session: session.clone(), chat: chat.to_vec(), through: *through })
        }
        ClientMsg::ChatCannotFollow { session, chat, epoch, why, .. } => {
            ToDaemon::ChatCannotFollow(wire::ChatCannotFollow {
                session: session.clone(),
                chat: chat.to_vec(),
                epoch: *epoch,
                why: wire_cannot_follow(*why).into(),
            })
        }
        _ => return None,
    })
}

fn wire_post(post: &ChatPost) -> wire::chat_post::Post {
    let what = match post {
        ChatPost::ToChat(bytes) => Posted::ToChat(bytes.to_vec()),
        ChatPost::Add { commit, welcome } => {
            Posted::Add(wire::chat_post::Add { commit: commit.to_vec(), welcome: welcome.to_vec() })
        }
        ChatPost::History { to, piece } => {
            Posted::History(wire::chat_post::History { to: to.to_vec(), piece: piece.to_vec() })
        }
    };
    wire::chat_post::Post { what: Some(what) }
}

/// A daemon's chat message, read: an answer on channel 0, or what a
/// watch tells on its channel.
fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::ChatWatching(w) => required("the chat's status", w.status)
            .and_then(status_of)
            .map(|status| ServerMsg::ChatWatching { id, status, session: w.session, held: w.held }),
        FromDaemon::ChatItem(item) => item_of(item).map(ServerMsg::ChatItem),
        FromDaemon::ChatNews(n) => required("the chat's status", n.status).and_then(status_of).map(ServerMsg::ChatNews),
        FromDaemon::ChatEnded(e) => end_of(e.end).map(ServerMsg::ChatEnded),
        FromDaemon::ChatAgain(a) => again_of(a.again).map(ServerMsg::ChatAgain),
        FromDaemon::ChatPosted(p) => Ok(ServerMsg::ChatPosted { id, order: p.order, at: p.at }),
        FromDaemon::ChatKeyPackage(k) => Ok(ServerMsg::ChatKeyPackage { id, package: Bytes::from(k.package) }),
        FromDaemon::ChatRefused(r) => refusal_of(r).map(|refusal| ServerMsg::ChatRefused { id, refusal }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

/// An item held for this device: one of a kind this build doesn't know
/// is refused, since it couldn't be passed to the chat.
fn item_of(item: wire::ChatItem) -> Result<ChatItem> {
    use wire::chat_item::passed::What;
    let what = match required("what the item is", item.what.and_then(|passed| passed.what))? {
        What::ToChat(bytes) => ChatPassed::ToChat(Bytes::from(bytes)),
        What::Welcome(bytes) => ChatPassed::Welcome(Bytes::from(bytes)),
        What::History(bytes) => ChatPassed::History(Bytes::from(bytes)),
    };
    Ok(ChatItem { order: item.order, at: item.at, what })
}

/// Why a watch ended: a number this build doesn't know refuses it, and
/// the watch ends with its connection.
fn end_of(number: i32) -> Result<ChatEnd> {
    use wire::chat_ended::End;
    match End::try_from(number) {
        Ok(End::NoRole) => Ok(ChatEnd::NoRole),
        Ok(End::SessionEnded) => Ok(ChatEnd::SessionEnded),
        Ok(End::NewKey) => Ok(ChatEnd::NewKey),
        Ok(End::Unspecified) => bail!("why the watch ended is missing"),
        Err(_) => bail!("a watch ended for reason {number}, which this release doesn't know"),
    }
}

/// What may be asked again: a number this build doesn't know refuses it.
fn again_of(number: i32) -> Result<Again> {
    use wire::chat_again::Again as Kind;
    match Kind::try_from(number) {
        Ok(Kind::Kept) => Ok(Again::Kept),
        Ok(Kind::Unsealed) => Ok(Again::Unsealed),
        Ok(Kind::Room) => Ok(Again::Room),
        Ok(Kind::Unspecified) => bail!("what may be asked again is missing"),
        Err(_) => bail!("{number} may be asked again, which this release doesn't know"),
    }
}

/// A daemon's chat message, said.
fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::ChatWatching { status, session, held, .. } => FromDaemon::ChatWatching(wire::ChatWatching {
            status: Some(wire_status(status)),
            session: *session,
            held: *held,
        }),
        ServerMsg::ChatItem(item) => FromDaemon::ChatItem(wire_item(item)),
        ServerMsg::ChatNews(status) => FromDaemon::ChatNews(wire::ChatNews { status: Some(wire_status(status)) }),
        ServerMsg::ChatEnded(end) => FromDaemon::ChatEnded(wire::ChatEnded { end: wire_end(end).into() }),
        ServerMsg::ChatAgain(again) => FromDaemon::ChatAgain(wire::ChatAgain { again: wire_again(*again).into() }),
        ServerMsg::ChatPosted { order, at, .. } => FromDaemon::ChatPosted(wire::ChatPosted { order: *order, at: *at }),
        ServerMsg::ChatKeyPackage { package, .. } => {
            FromDaemon::ChatKeyPackage(wire::ChatKeyPackageGiven { package: package.to_vec() })
        }
        ServerMsg::ChatRefused { refusal, .. } => FromDaemon::ChatRefused(wire_refusal(refusal)),
        _ => return None,
    })
}

fn wire_item(item: &ChatItem) -> wire::ChatItem {
    use wire::chat_item::passed::What;
    let what = match &item.what {
        ChatPassed::ToChat(bytes) => What::ToChat(bytes.to_vec()),
        ChatPassed::Welcome(bytes) => What::Welcome(bytes.to_vec()),
        ChatPassed::History(bytes) => What::History(bytes.to_vec()),
    };
    wire::ChatItem { order: item.order, at: item.at, what: Some(wire::chat_item::Passed { what: Some(what) }) }
}

fn wire_end(end: &ChatEnd) -> wire::chat_ended::End {
    use wire::chat_ended::End;
    match end {
        ChatEnd::NoRole => End::NoRole,
        ChatEnd::SessionEnded => End::SessionEnded,
        ChatEnd::NewKey => End::NewKey,
    }
}

fn wire_again(again: Again) -> wire::chat_again::Again {
    use wire::chat_again::Again as Kind;
    match again {
        Again::Kept => Kind::Kept,
        Again::Unsealed => Kind::Unsealed,
        Again::Room => Kind::Room,
    }
}
