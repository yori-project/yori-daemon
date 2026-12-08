//! Whether the daemon goes direct to the machines it reaches through a
//! relay: a fact only its process has,
//! told in `Net` (D27), and to an Owner's client on this machine as it
//! connects and as it changes (what the app shows).

use crate::{Conn, Daemon, TaskGuard};
use std::sync::{Arc, Weak};
use yori_net::relay::SystemNetworks;
use yori_proto::{self as proto, DirectPaths, ServerMsg};

impl Daemon {
    /// Off while the networks its listeners or its own dials act on can't
    /// be read: it then goes through its relays alone (the owner's answer
    /// of 2026-11-24).
    pub(crate) fn direct_paths(&self) -> DirectPaths {
        match self.networks_now().iter().any(SystemNetworks::unreadable) {
            true => DirectPaths::OffNetworksUnreadable,
            false => DirectPaths::On,
        }
    }

    /// Tell `conn` whether direct paths are on now, before anything it
    /// asks is answered, and again each time that changes, until the task
    /// this returns is dropped: an Owner of the machine on its own socket
    /// only (whose app shows this machine's networks), and only a client
    /// that reads `DirectPaths`.
    pub(crate) async fn tell_direct_paths(self: &Arc<Self>, conn: &Conn) -> Option<TaskGuard> {
        if !conn.grant.owns_machine() || conn.peer.is_network() || conn.version < proto::CHAT_SINCE {
            return None;
        }
        let out = conn.out.clone();
        let said = self.direct_paths();
        out.send((0, ServerMsg::DirectPaths { direct_paths: said })).await.ok()?;
        let me = Arc::downgrade(self);
        Some(TaskGuard::spawn(async move {
            let mut said = said;
            while let Some(now) = changed(&me).await {
                if now != said {
                    said = now;
                    if out.send((0, ServerMsg::DirectPaths { direct_paths: now })).await.is_err() {
                        return;
                    }
                }
            }
        }))
    }

    /// Every view of the networks the daemon acts on now: its own dials',
    /// and each bound endpoint's.
    fn networks_now(&self) -> Vec<SystemNetworks> {
        let listening = self.listening.lock().unwrap().networks.clone();
        self.config.networks.iter().cloned().chain(listening).collect()
    }
}

/// Once any of the daemon's views of the networks says otherwise of
/// whether they can be read, or the endpoints bound change: whether
/// direct paths are on then. `None` once the daemon is gone.
async fn changed(daemon: &Weak<Daemon>) -> Option<DirectPaths> {
    let (mut views, mut bound) = {
        let daemon = daemon.upgrade()?;
        let views: Vec<_> = daemon.networks_now().iter().map(SystemNetworks::unreadable_changes).collect();
        (views, daemon.networks_bound.subscribe())
    };
    let any_view = async {
        match views.is_empty() {
            true => std::future::pending().await,
            false => {
                drop(futures_util::future::select_all(views.iter_mut().map(|view| Box::pin(view.changed()))).await)
            }
        }
    };
    tokio::select! {
        () = any_view => {}
        _ = bound.changed() => {}
    }
    Some(daemon.upgrade()?.direct_paths())
}
