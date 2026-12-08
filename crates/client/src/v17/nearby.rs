//! The machines nearby, told as the daemon finds them:
//! [`crate::Client::watch_nearby`]'s task.
//!
//! The daemon looks and tells (`WatchNearby`, on a channel of the watch's
//! own: `NearbyFound`, `NearbyGone`); this passes each on as it comes, and
//! never asks again to learn of one. The watch outlives a connection:
//! when the one it was asked on ends it says the daemon is away (a fact
//! of the transport, which only this side knows: nobody looks, and
//! nothing found is known), and it is asked again once the daemon
//! answers, as an invitation is waited on again. Dropping the watch
//! closes its channel, and the daemon stops looking.

use super::Core;
use super::link::{Link, Opened, Waiter};
use crate::{Error, Fingerprint, Nearby, NearbyEvent};
use std::collections::BTreeSet;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};
use yori_proto::{ClientMsg, ServerMsg};

impl Core {
    /// `WatchNearby` on `link`: the watch's channel.
    async fn watch_nearby(&self, link: &Arc<Link>) -> Result<Opened, Error> {
        if !link.capabilities.iter().any(|c| c == "nearby-pushed") {
            return Err(Error::NotAnswered(NOT_TOLD.into()));
        }
        let id = self.id();
        let (reply, answer) = oneshot::channel();
        link.waiting.lock().unwrap().insert(id, Waiter::Pairing { reply });
        if let Err(e) = link.send(0, &ClientMsg::WatchNearby { id }).await {
            link.waiting.lock().unwrap().remove(&id);
            return Err(e);
        }
        answer.await.map_err(|_| Error::Disconnected)?
    }
}

/// What a daemon older than `"nearby-pushed"` is said to do.
pub(crate) const NOT_TOLD: &str =
    "this machine's daemon doesn't tell the machines nearby as it finds them (it is an older build): ask it instead";

/// A watch's task: ask the daemon to watch, pass on what it tells, and ask
/// again from the next connection when one ends, until the watch is
/// dropped (`events` closes: its channel is closed first) or the daemon
/// refuses (said, then nothing more).
pub(crate) async fn run(core: Arc<Core>, events: mpsc::Sender<NearbyEvent>) {
    let mut old: Option<Arc<Link>> = None;
    loop {
        // The connection now, or the next one after the one that ended.
        let asked = tokio::select! {
            asked = ask(&core, &mut old) => asked,
            () = events.closed() => return,
        };
        let (link, mut opened) = match asked {
            Ok(opened) => opened,
            Err(why) => {
                let _ = events.send(NearbyEvent::Ended(why)).await;
                return;
            }
        };
        let key = format!("nearby on channel {}", opened.channel);
        if events.send(NearbyEvent::Watching).await.is_err() {
            link.close(opened.channel, &key).await;
            return;
        }
        // The machines told on this connection: one never told isn't said gone.
        let mut told: BTreeSet<Fingerprint> = BTreeSet::new();
        loop {
            let msg = tokio::select! {
                msg = opened.inbox.recv() => msg,
                () = events.closed() => {
                    link.close(opened.channel, &key).await;
                    return;
                }
            };
            let event = match msg {
                Some(ServerMsg::NearbyFound(m)) => {
                    let fingerprint = Fingerprint(m.fingerprint.0);
                    told.insert(fingerprint);
                    NearbyEvent::Found(Nearby { name: m.name, fingerprint, addresses: m.addresses })
                }
                Some(ServerMsg::NearbyGone { fingerprint }) => {
                    let fingerprint = Fingerprint(fingerprint.0);
                    if !told.remove(&fingerprint) {
                        continue;
                    }
                    NearbyEvent::Gone(fingerprint)
                }
                // The daemon's looking ended by itself: said, with its
                // reason, and nothing follows.
                Some(ServerMsg::NearbyEnded { why }) => {
                    let _ = events.send(NearbyEvent::Ended(why)).await;
                    link.close(opened.channel, &key).await;
                    return;
                }
                Some(_) => continue,
                // The connection ended: nothing it told is known any more.
                None => break,
            };
            if events.send(event).await.is_err() {
                link.close(opened.channel, &key).await;
                return;
            }
        }
        // Said: the daemon looks no longer (for all this side knows), and
        // nothing it found is known, so nobody reads the silence as
        // "nothing nearby".
        if events.send(NearbyEvent::Away).await.is_err() {
            return;
        }
        old = Some(link);
    }
}

/// Ask the daemon to watch: on the connection now, or (after `old` ended,
/// or with none yet) the next one, and the one after while each ends
/// first: `old` is always the connection asked last, so the next one is
/// the one after it, never one after a connection made meanwhile. Why
/// not, in words, when the daemon refuses or the client has gone.
async fn ask(core: &Arc<Core>, old: &mut Option<Arc<Link>>) -> Result<(Arc<Link>, Opened), String> {
    loop {
        let link = match (old.as_ref(), core.current()) {
            (None, Ok(now)) => now,
            (old, _) => core.next_link(old).await.ok_or_else(|| Error::Closed.to_string())?,
        };
        match core.watch_nearby(&link).await {
            Ok(opened) => return Ok((link, opened)),
            // That connection ended too: the next one after it.
            Err(Error::Disconnected) => *old = Some(link),
            Err(e) => return Err(e.to_string()),
        }
    }
}
