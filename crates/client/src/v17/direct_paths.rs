//! Whether this machine goes direct to the machines it reaches through a
//! relay, as its daemon tells an Owner's client on it:
//! [`Client::direct_paths`]. Its fact, never worked out here: told right after
//! `Welcome` and as it changes, and kept as it was told.

use super::Core;
use crate::{Client, DirectPaths, Runtime};
use std::sync::Arc;
use tokio::sync::watch;
use yori_proto::ServerMsg;

impl Client {
    /// Whether this machine goes direct, as its daemon tells it, kept
    /// current: on a client of this machine's own daemon by an Owner of
    /// it, from a daemon that tells it (protocol 39). On until told
    /// otherwise.
    pub fn direct_paths(&self) -> DirectPathsTold {
        DirectPathsTold { told: self.core.news.direct_paths.subscribe(), _runtime: self.runtime.clone() }
    }
}

/// Whether this machine goes direct, as its daemon told it:
/// [`Client::direct_paths`].
pub struct DirectPathsTold {
    told: watch::Receiver<DirectPaths>,
    _runtime: Arc<Runtime>,
}

impl DirectPathsTold {
    /// As told last.
    pub fn now(&self) -> DirectPaths {
        *self.told.borrow()
    }

    /// What is told once it has changed; `None` once the client has
    /// shut down.
    pub async fn next(&mut self) -> Option<DirectPaths> {
        self.told.changed().await.ok()?;
        Some(*self.told.borrow_and_update())
    }
}

impl Core {
    /// Keep what `msg` tells of whether this machine goes direct, if it
    /// tells it.
    pub(super) fn told_its_direct_paths(&self, msg: &ServerMsg) {
        let ServerMsg::DirectPaths { direct_paths } = msg else { return };
        let told = match direct_paths {
            yori_proto::DirectPaths::On => DirectPaths::On,
            yori_proto::DirectPaths::OffNetworksUnreadable => DirectPaths::OffNetworksUnreadable,
        };
        self.news.direct_paths.send_if_modified(|now| std::mem::replace(now, told) != told);
    }
}
