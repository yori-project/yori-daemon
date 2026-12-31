//! Reading the daemon's messages ([`read`]): answers to their requests,
//! events to the listing, a channel's messages to whoever opened it.

use super::link::{Link, Opened, Opening, Route, Waiter};
use super::listing::{Took, skip_change, take};
use super::speech::Read;
use super::unread::{Unread, UnreadKind, UnreadLog};
use super::{Core, Rd, chat, exec, files, history, removals, sharing};
use crate::{Error, SessionId};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use yori_proto::{self as proto, ClientMsg, ServerMsg};

/// Read the daemon's messages until the connection ends: answers to their
/// requests, events to the listing, a terminal's messages to its channel.
pub(super) async fn read(mut rd: proto::Reader<Rd>, link: Arc<Link>, core: Arc<Core>) {
    let mut gone = link.gone.subscribe();
    let mut unread = UnreadLog::default();
    loop {
        let frame = tokio::select! {
            frame = proto::recv_frame(&mut rd) => frame,
            _ = gone.wait_for(|g| *g) => break,
        };
        let Ok(Some(frame)) = frame else { break };
        // What this build can't read is logged, and the rest go on.
        let (channel, msg) = match link.speech.read(&frame) {
            Read::Message(channel, msg) => (channel, *msg),
            Read::ChangeUnread { seq, why } => {
                change_unread(&link, &core, &mut unread, seq, why);
                continue;
            }
            Read::Unread(what) => {
                unread.log(&what, "passed over");
                continue;
            }
            Read::NotAnswered { id, field, why } => {
                unread.log(&Unread::message(0, field, &why), "its request not answered");
                not_answered(&link, id, why);
                continue;
            }
            Read::UnreadOnChannel { channel, id, field, why } => {
                unread.log(&Unread::message(channel, field, &why), after_unread_on_channel(id));
                unread_on_channel(&link, channel, id, &why);
                continue;
            }
        };
        if channel == 0 {
            core.told_as_an_owner(&link, &msg);
            on_channel_0(&link, &core, msg);
        } else {
            on_channel(&link, channel, msg);
        }
    }
    link.end();
    core.lost(&link);
}

/// Event `seq`, whose change couldn't be read (`why`): its listing moves
/// past it, and is read afresh unless it is already, or is past it.
fn change_unread(link: &Arc<Link>, core: &Core, unread: &mut UnreadLog, seq: u64, why: String) {
    let took = skip_change(&mut core.listing.lock().unwrap(), seq);
    let unread_change = Unread { kind: UnreadKind::Change, why: format!("event {seq}'s change, {why}") };
    unread.log(&unread_change, after_unread_change(&took));
    if took == Took::Gap {
        resubscribe(link, core);
    }
}

/// What follows a change that couldn't be read, as the listing `took` it.
pub(super) fn after_unread_change(took: &Took) -> &'static str {
    match took {
        Took::Gap => "the sessions are listed afresh",
        Took::Same | Took::Changed => {
            "passed over: the sessions are being listed afresh already, or the listing is past it"
        }
    }
}

fn on_channel_0(link: &Arc<Link>, core: &Core, msg: ServerMsg) {
    if let ServerMsg::OpenAsked(event) = msg {
        let _ = core.actions.send(Some((Arc::downgrade(link), event)));
        return;
    }
    if let ServerMsg::Setup { id: 0, reply: yori_proto::setup::Reply::Steps(steps) } = msg {
        core.setup_told(steps);
        return;
    }
    if let ServerMsg::Sandbox { id: 0, reply: yori_proto::sandbox::Reply::State(state) } = msg {
        core.sandbox_told(link, *state);
        return;
    }
    // Another machine's words, made safe as they come in.
    if let ServerMsg::LetInNoMore { why } = &msg {
        *link.cut_off.lock().unwrap() = Some(crate::peer_text(why));
    }
    if let ServerMsg::Browser(b) = &msg
        && b.id().is_none()
    {
        if let ServerMsg::Browser(b) = msg {
            core.deliver_browser_push(b);
        }
        return;
    }
    let (removal, took) = {
        let mut listing = core.listing.lock().unwrap();
        (removals::removal_in(&listing, &msg), take(&mut listing, &msg, link.sees_all))
    };
    tell_news(core, &msg, &took);
    // Before the list that no longer has it.
    removals::tell(core, removal, &took);
    match took {
        Took::Changed => core.publish(),
        Took::Same => {}
        Took::Gap => resubscribe(link, core),
    }
    answer_waiter(link, msg);
}

/// What `msg` on channel 0, which did `took` to the listing, tells this
/// client's news: the machines this home dials, who has access, and the
/// session histories.
fn tell_news(core: &Core, msg: &ServerMsg, took: &Took) {
    // The machines this home dials changed, or may have while this client
    // wasn't told (a fresh snapshot): read again.
    let reread = match msg {
        ServerMsg::Event { change: proto::Change::Machines, .. } => *took == Took::Changed,
        ServerMsg::Snapshot { .. } => true,
        _ => false,
    };
    if reread {
        core.reread.notify_one();
    }
    // Who has access changed, or may have meanwhile (a fresh snapshot, or
    // resuming: a nudge isn't kept for anyone): told.
    let access = matches!(msg, ServerMsg::AccessChanged | ServerMsg::Snapshot { .. } | ServerMsg::Resumed { .. });
    if access {
        core.access.send_modify(|n| *n = n.wrapping_add(1));
    }
    // A session history's new entry, as it was recorded;
    // and after a fresh snapshot or a resume, entries may have been missed
    // (they aren't kept for resuming).
    match msg {
        ServerMsg::HistoryAdded { session, entry } => {
            let session = SessionId::new(proto::id_address(*session));
            let entry = Box::new(history::entry(entry.clone()));
            let _ = core.history.send(crate::HistoryNews::Entry { session, entry });
        }
        ServerMsg::Snapshot { .. } | ServerMsg::Resumed { .. } => {
            drop(core.history.send(crate::HistoryNews::ReadAgain))
        }
        _ => {}
    }
}

/// An event came after a gap: subscribe again, which replaces the
/// subscription and is answered with a fresh snapshot. If it can't be
/// sent now, the connection is dropped instead, and the next resumes
/// from the last event applied.
fn resubscribe(link: &Link, core: &Core) {
    let id = core.id();
    let again = link.speech.frame(0, &ClientMsg::Subscribe { id, session: None, after: None });
    let sent = again.is_ok_and(|frame| link.out.try_send(frame).is_ok());
    if !sent {
        link.end();
    }
}

/// Request `id` got nothing this client could read (`why`): whoever
/// waits for it is told so, never as the daemon's refusal.
fn not_answered(link: &Link, id: u64, why: String) {
    let Some(waiter) = link.waiting.lock().unwrap().remove(&id) else { return };
    waiter.fail(Error::NotAnswered(why));
}

/// A message this client couldn't read on `channel`, other than 0. One
/// answering request `id` leaves it not answered, and the channel it
/// opened is closed again, since nothing here reads it, so the daemon stops what
/// runs there. One on a channel already open is an error to whoever
/// opened it, which ends a chat's watch.
fn unread_on_channel(link: &Arc<Link>, channel: u16, id: u64, why: &str) {
    if id == 0 {
        let message = format!("a message from the daemon couldn't be read: {why}");
        return route(link, channel, ServerMsg::Error { id: None, message });
    }
    link.close_soon(channel);
    not_answered(link, id, format!("its answer couldn't be read: {why}"));
}

/// What follows a message on a channel other than 0 that couldn't be
/// read, answering request `id` (0 for none) ([`unread_on_channel`]).
fn after_unread_on_channel(id: u64) -> &'static str {
    match id {
        0 => "told as an error to whatever reads its channel",
        _ => "its request not answered, and the channel it opened closed",
    }
}

/// Answer the request `msg` answers, if one waits for it. One waiting for
/// a channel of its own is refused, as answered on channel 0.
fn answer_waiter(link: &Arc<Link>, msg: ServerMsg) {
    let Some(id) = msg.id() else { return };
    let Some(waiter) = link.waiting.lock().unwrap().remove(&id) else { return };
    match waiter {
        Waiter::Answer(reply) => drop(reply.send(Ok(msg))),
        Waiter::Worktrees(waiting) => waiting.answered(link, id, msg),
        Waiter::Chat { reply } => chat::not_opened(reply, msg),
        other => answer_channel_refusal(other, msg),
    }
}

/// Refuse a waiter that expected a transfer/session channel of its own.
fn answer_channel_refusal(waiter: Waiter, msg: ServerMsg) {
    match waiter {
        Waiter::Pairing { reply } => drop(reply.send(Err(refused_on_channel_0(msg, "a pairing")))),
        Waiter::Attach { reply, .. } => drop(reply.send(Err(refused_on_channel_0(msg, "an attach")))),
        Waiter::Invite { reply } => drop(reply.send(Err(refused_on_channel_0(msg, "an invite")))),
        Waiter::Read { reply } => drop(reply.send(Err(read_refused(msg)))),
        Waiter::Write { reply } => drop(reply.send(Err(write_refused(msg)))),
        Waiter::Exec { reply } => drop(reply.send(Err(refused_on_channel_0(msg, "an exec")))),
        Waiter::Answer(_) | Waiter::Worktrees(_) | Waiter::Chat { .. } => {}
    }
}

/// Why a request waiting for a channel of its own (`what`) was answered
/// with `msg` on channel 0 instead.
fn refused_on_channel_0(msg: ServerMsg, what: &str) -> Error {
    match msg {
        ServerMsg::Error { message, .. } => Error::Refused(message),
        _ => Error::NotAnswered(format!("the daemon answered {what} on channel 0")),
    }
}

/// Why a read was answered with `msg` on channel 0, not its channel: a
/// refusal as a value is the read's own ([`files::refused`]).
fn read_refused(msg: ServerMsg) -> Error {
    match msg {
        ServerMsg::Refused { refusal, .. } => files::refused(refusal),
        msg => refused_on_channel_0(msg, "a read"),
    }
}

fn write_refused(msg: ServerMsg) -> Error {
    match msg {
        ServerMsg::Refused { refusal, .. } => files::refused(refusal),
        msg => refused_on_channel_0(msg, "a write"),
    }
}

fn on_channel(link: &Arc<Link>, channel: u16, msg: ServerMsg) {
    if exec::started(link, channel, &msg) || chat::opened(link, channel, &msg) {
        return;
    }
    match msg {
        // A pairing's channel, or a watch of the machines nearby's, opened the
        // same way.
        msg @ (ServerMsg::Pairing { .. } | ServerMsg::WatchingNearby { .. }) => pairing_opened(link, channel, msg),
        ServerMsg::Inviting { id, invite, code } => invite_opened(link, channel, id, invite, code),
        ServerMsg::Reading { id, file } => read_opened(link, channel, id, file),
        ServerMsg::Ready { id } => write_opened(link, channel, id),
        msg @ ServerMsg::Attached { .. } => attached(link, channel, msg),
        msg => route(link, channel, msg),
    }
}

/// A pairing's channel, or a nearby watch's, opened by `msg`.
fn pairing_opened(link: &Arc<Link>, channel: u16, msg: ServerMsg) {
    let (ServerMsg::Pairing { id, .. } | ServerMsg::WatchingNearby { id }) = msg else { return };
    let waiter = link.waiting.lock().unwrap().remove(&id);
    let Some(Waiter::Pairing { reply }) = waiter else { return };
    let (tx, inbox) = mpsc::unbounded_channel();
    let what = if matches!(msg, ServerMsg::Pairing { .. }) { "pairing" } else { "nearby" };
    let key = format!("{what} on channel {channel}");
    link.routes.lock().unwrap().insert(channel, Route { key: key.clone(), tx });
    // The daemon's own time left, so a countdown here needs nothing of
    // this machine's clock but its pace.
    let (anywhere, ends) = match msg {
        ServerMsg::Pairing { pairing, .. } => (
            pairing.anywhere,
            pairing.window_secs.map(|secs| std::time::Instant::now() + Duration::from_secs(u64::from(secs))),
        ),
        _ => (None, None),
    };
    if reply.send(Ok(Opened { channel, inbox, anywhere, ends })).is_err() {
        // Nobody waits for it any more: close it again (a window closes).
        link.mark_closing(&key);
        link.close_soon(channel);
    }
}

/// An invite's channel, opened.
fn invite_opened(link: &Arc<Link>, channel: u16, id: u64, invite: proto::InviteInfo, code: Option<String>) {
    let waiter = link.waiting.lock().unwrap().remove(&id);
    let Some(Waiter::Invite { reply }) = waiter else { return };
    let (tx, inbox) = mpsc::unbounded_channel();
    let key = format!("invite {}", invite.id);
    link.routes.lock().unwrap().insert(channel, Route { key: key.clone(), tx });
    if reply.send(Ok(sharing::InviteOpening { channel, invite, code, inbox })).is_err() {
        // Nobody waits for it any more: stop waiting on it.
        link.mark_closing(&key);
        link.close_soon(channel);
    }
}

/// A read's channel, opened.
fn read_opened(link: &Arc<Link>, channel: u16, id: u64, file: proto::FileInfo) {
    let waiter = link.waiting.lock().unwrap().remove(&id);
    let Some(Waiter::Read { reply }) = waiter else { return };
    let (tx, inbox) = mpsc::unbounded_channel();
    let key = format!("read on channel {channel}");
    link.routes.lock().unwrap().insert(channel, Route { key: key.clone(), tx });
    if reply.send(Ok(files::ReadOpening { channel, file, inbox })).is_err() {
        // Nobody waits for it any more: cancel it.
        link.mark_closing(&key);
        link.close_soon(channel);
    }
}

/// A write's channel, opened.
fn write_opened(link: &Arc<Link>, channel: u16, id: u64) {
    let waiter = link.waiting.lock().unwrap().remove(&id);
    let Some(Waiter::Write { reply }) = waiter else { return };
    let (tx, inbox) = mpsc::unbounded_channel();
    let key = format!("write on channel {channel}");
    link.routes.lock().unwrap().insert(channel, Route { key: key.clone(), tx });
    if reply.send(Ok(files::WriteOpening { channel, inbox })).is_err() {
        link.mark_closing(&key);
        link.close_soon(channel);
    }
}

/// A terminal's channel, opened by `Attached`.
fn attached(link: &Arc<Link>, channel: u16, msg: ServerMsg) {
    let ServerMsg::Attached { id, terminal, cols, rows, screen, terminal_id } = msg else { return };
    let waiter = link.waiting.lock().unwrap().remove(&id);
    let Some(Waiter::Attach { key, history, reply }) = waiter else { return };
    let (tx, inbox) = mpsc::unbounded_channel();
    link.routes.lock().unwrap().insert(channel, Route { key: key.clone(), tx });
    let opening = Opening { channel, history, terminal, terminal_id, cols, rows, screen, inbox };
    if reply.send(Ok(opening)).is_err() {
        // Nobody waits for it any more: close it again.
        link.closing.lock().unwrap().entry(key).or_insert_with(|| watch::channel(false).0);
        link.close_soon(channel);
    }
}

/// Anything else on `channel`: to whoever opened it, which a `Closed`
/// ends.
fn route(link: &Link, channel: u16, msg: ServerMsg) {
    let closed = matches!(msg, ServerMsg::Closed);
    let mut routes = link.routes.lock().unwrap();
    if let Some(route) = routes.get(&channel) {
        // An attachment that has ended reads nothing more.
        let _ = route.tx.send(msg);
    }
    if closed && let Some(route) = routes.remove(&channel) {
        drop(routes);
        link.closed(&route.key);
    }
}
