//! The latest release a machine's daemon told:
//! [`Client::latest_release`].
//!
//! The daemon checks for releases and tells every Owner of its machine
//! the newest signed one (`Release`, right after `Welcome` and again as it
//! changes); this keeps what it told last. Nothing is asked, polled or
//! worked out here. What was told is kept through a reconnect (the
//! daemon tells again as soon as it welcomes the next connection), and
//! forgotten when the daemon welcoming it is one that tells none.

use super::Core;
use super::link::Link;
use crate::{Client, Runtime};
use std::sync::Arc;
use tokio::sync::watch;
use yori_proto::ServerMsg;

impl Client {
    /// The newest signed release this machine's daemon knows of, as it
    /// tells it, kept current. `None` until it tells one: before its
    /// first check has succeeded, from a daemon that doesn't check
    /// (`check_for_updates = false`) or doesn't tell
    /// ([`crate::Feature::Release`]), and on a client that isn't an Owner
    /// of the machine. It may be older than, or the same as, what the
    /// machine runs ([`Client::version`]): compare them
    /// (`yori_proto::release::is_newer`).
    pub fn latest_release(&self) -> LatestRelease {
        LatestRelease { latest: self.core.news.latest_release.subscribe(), _runtime: self.runtime.clone() }
    }
}

/// The latest release a machine's daemon told: [`Client::latest_release`].
pub struct LatestRelease {
    latest: watch::Receiver<Option<String>>,
    _runtime: Arc<Runtime>,
}

impl LatestRelease {
    /// The version told last (`0.4.18`), if any.
    pub fn now(&self) -> Option<String> {
        self.latest.borrow().clone()
    }

    /// What is told once it has changed (the latest, if it changed
    /// several times meanwhile); `None` once the client has shut down.
    pub async fn next(&mut self) -> Option<Option<String>> {
        self.latest.changed().await.ok()?;
        Some(self.latest.borrow_and_update().clone())
    }
}

impl Core {
    /// Keep what `msg` tells of the latest release, if it tells of one.
    pub(super) fn told_of_a_release(&self, msg: &ServerMsg) {
        if let ServerMsg::Release { latest } = msg {
            self.keep_latest_release(latest.clone());
        }
    }

    /// `link` is the connection now: what a daemon that tells of
    /// releases told before is kept until it tells again, and forgotten
    /// if this one never will.
    pub(super) fn reached_for_releases(&self, link: &Link) {
        if !link.capabilities.iter().any(|c| c == "release") {
            self.keep_latest_release(None);
        }
    }

    fn keep_latest_release(&self, told: Option<String>) {
        self.news.latest_release.send_if_modified(|latest| {
            let news = *latest != told;
            if news {
                *latest = told;
            }
            news
        });
    }
}
