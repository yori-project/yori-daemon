//! The files a machine's daemon didn't read, as it says them to an Owner's
//! client: [`Client::files_not_read`]. A daemon that tells them (it listed
//! `files-not-read-news`, as this client's hello does) tells them right
//! after `Welcome` and whenever they change; one that doesn't (0.1.2) is
//! asked `Status` once on each connection, and a change while it runs is
//! seen at the next connect; one whose status carries none (0.1.1's) leaves
//! them not told. Kept with what the connection said ([`super::said`]):
//! what one says before it is the client's waits until it is, and a lost
//! connection leaves them not told until the next one says them. Nothing
//! is polled or worked out here.

use super::Core;
use super::link::Link;
use crate::{Client, Runtime};
use std::sync::Arc;
use tokio::sync::watch;
use yori_proto::{FilesNotRead, ServerMsg};

impl Client {
    /// The files this machine's daemon left alone (a later release's, or
    /// needing a feature this release lacks) and set aside (found damaged,
    /// with where its copy went), kept current: on a client of an Owner of
    /// the machine. `None` while not told: before its daemon has said them
    /// on this connection, while there is none, from a daemon of 0.1.1
    /// (which can't say them), and on a member's client (never told). Never
    /// "none" when it doesn't know.
    pub fn files_not_read(&self) -> FilesNotReadTold {
        FilesNotReadTold { told: self.core.said.files_not_read.subscribe(), _runtime: self.runtime.clone() }
    }
}

/// The files a machine's daemon didn't read, as it said them:
/// [`Client::files_not_read`].
pub struct FilesNotReadTold {
    told: watch::Receiver<Option<FilesNotRead>>,
    _runtime: Arc<Runtime>,
}

impl FilesNotReadTold {
    /// As said last on this connection; `None` while not told.
    pub fn now(&self) -> Option<FilesNotRead> {
        self.told.borrow().clone()
    }

    /// What is said once it has changed (the latest, if it changed several
    /// times meanwhile); `None` once the client has shut down.
    pub async fn next(&mut self) -> Option<Option<FilesNotRead>> {
        self.told.changed().await.ok()?;
        Some(self.told.borrow_and_update().clone())
    }
}

impl Core {
    /// Keep the files not read `msg` tells on `link`, if it tells them.
    pub(super) fn told_files_not_read(&self, link: &Arc<Link>, msg: &ServerMsg) {
        let ServerMsg::FilesNotRead(files) = msg else { return };
        self.link_said_files_not_read(link, files.clone());
    }
}
