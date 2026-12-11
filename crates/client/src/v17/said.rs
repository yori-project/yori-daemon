//! What a connection said of its daemon: its build ([`crate::Client::build`])
//! and, to an Owner of the machine, the files it didn't read
//! ([`crate::Client::files_not_read`]) and, on its own socket, the forwards
//! it holds ([`crate::Client::forward_list`]), which end with it. Each connection keeps what it said
//! ([`Link`]), and the client knows only what its connection now said:
//! what one says before it is the client's waits until it is, and what a
//! lost one said goes with it.
//!
//! Most say it by themselves: the build in the welcome, the files told
//! after it. Two don't, and an Owner's connection asks their `Status` once:
//! a daemon of major 1 without `files-not-read-news` (0.1.2), for the
//! files, and a daemon of 0.1.1, whose welcome says no build, for its build
//! (its status carries no files, which stay not told). A member is refused
//! `Status`, so its client of 0.1.1 never knows the build.

use super::Core;
use super::link::Link;
use super::speech::Speech;
use crate::Error;
use crate::forwards::Forward;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use yori_proto::{Build, ClientMsg, DaemonStatus, FilesNotRead, ServerMsg, capability};

/// What the client's connection now said of its daemon.
pub(super) struct Said {
    /// Its build: `None` while there is no connection, or it said none.
    pub build: watch::Sender<Option<Build>>,
    /// The files it didn't read: `None` until said.
    pub files_not_read: watch::Sender<Option<FilesNotRead>>,
    /// The forwards it holds: `None` until told.
    pub forwards: watch::Sender<Option<Vec<Forward>>>,
}

impl Default for Said {
    fn default() -> Said {
        Said { build: watch::channel(None).0, files_not_read: watch::channel(None).0, forwards: watch::channel(None).0 }
    }
}

/// What a daemon is asked of its `Status` once on a connection, for what it
/// doesn't say by itself.
#[derive(Clone, Copy)]
enum Asked {
    /// Its build: a daemon of 0.1.1.
    Build,
    /// The files it didn't read: a daemon of 0.1.2.
    FilesNotRead,
}

impl Core {
    /// `link` is now the connection: what it said is what the client knows,
    /// and what it doesn't say by itself is asked of its `Status`.
    pub(super) fn installed_what_it_said(self: &Arc<Self>, link: &Arc<Link>) {
        self.publish_if_current(link, &link.build, &self.said.build);
        self.publish_if_current(link, &link.files_not_read, &self.said.files_not_read);
        self.publish_if_current(link, &link.forwards, &self.said.forwards);
        if let Some(asked) = asked_of(link) {
            self.ask_status_once(link, asked);
        }
    }

    /// `link` said the files the daemon didn't read.
    pub(super) fn link_said_files_not_read(&self, link: &Arc<Link>, files: FilesNotRead) {
        self.link_said(link, &link.files_not_read, Some(files), &self.said.files_not_read);
    }

    /// `link` told the forwards the daemon holds.
    pub(super) fn link_told_forwards(&self, link: &Arc<Link>, forwards: Vec<Forward>) {
        self.link_said(link, &link.forwards, Some(forwards), &self.said.forwards);
    }

    /// The connection was lost, or closed for good: what it said goes with
    /// it.
    pub(super) fn forget_what_it_said(&self) {
        keep(&self.said.build, None);
        keep(&self.said.files_not_read, None);
        keep(&self.said.forwards, None);
    }

    /// Ask `link`'s daemon its `Status` once, keeping what `asked` wants of
    /// it while `link` is the connection.
    fn ask_status_once(self: &Arc<Self>, link: &Arc<Link>, asked: Asked) {
        let (core, link, id) = (Arc::downgrade(self), link.clone(), self.id());
        tokio::spawn(async move {
            let Some(status) = asked_status(&link, id).await else { return };
            let Some(core) = core.upgrade() else { return };
            match asked {
                Asked::Build => core.link_said(&link, &link.build, Some(status.build), &core.said.build),
                Asked::FilesNotRead => core.link_said_files_not_read(&link, status.files_not_read()),
            }
        });
    }

    /// `link` said `value`: kept in its `slot`, and published `into` the
    /// client's watch if it is the connection now.
    fn link_said<T: Clone + PartialEq>(&self, link: &Arc<Link>, slot: &Mutex<T>, value: T, into: &watch::Sender<T>) {
        *slot.lock().unwrap() = value;
        self.publish_if_current(link, slot, into);
    }

    /// Publish what `link` keeps in `slot` `into` the client's watch while
    /// `link` is the connection. Holding `slot`'s lock, so what it says
    /// next is published after this, never before; and under the
    /// connection's, so a loss of `link` comes either first (nothing is
    /// published) or after (and clears it).
    fn publish_if_current<T: Clone + PartialEq>(&self, link: &Arc<Link>, slot: &Mutex<T>, into: &watch::Sender<T>) {
        let said = slot.lock().unwrap();
        let now = self.link.borrow();
        if now.as_ref().is_some_and(|current| Arc::ptr_eq(current, link)) {
            keep(into, said.clone());
        }
    }
}

/// What an Owner's `link` asks of its daemon's `Status`, if anything: what
/// the daemon doesn't say by itself.
fn asked_of(link: &Link) -> Option<Asked> {
    if !link.sees_all {
        return None;
    }
    let tells_files = link.capabilities.iter().any(|c| c == capability::FILES_NOT_READ_NEWS);
    match link.speech {
        Speech::Legacy => Some(Asked::Build),
        Speech::One if tells_files => None,
        Speech::One => Some(Asked::FilesNotRead),
    }
}

/// `value` in `into`, telling its watchers only if it changed.
fn keep<T: PartialEq>(into: &watch::Sender<T>, value: T) {
    into.send_if_modified(|now| {
        let news = *now != value;
        if news {
            *now = value;
        }
        news
    });
}

/// `Status` (request `id`) on `link`; `None`, logged unless the connection
/// ended, if it doesn't answer it.
async fn asked_status(link: &Link, id: u64) -> Option<DaemonStatus> {
    match link.ask(id, ClientMsg::Status { id }).await {
        Ok(ServerMsg::Status { status, .. }) => Some(status),
        Ok(other) => {
            tracing::warn!("the daemon answered its status with {other:?}");
            None
        }
        Err(Error::Disconnected) => None,
        Err(e) => {
            tracing::warn!("the daemon's status couldn't be asked: {e}");
            None
        }
    }
}
