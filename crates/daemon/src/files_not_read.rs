//! The files a daemon didn't read: each kind it left alone and each file
//! it set aside, as `Status` says them ([`Daemon::files_not_read`]), and
//! told by itself to each Owner of the machine whose client asked for them
//! (the capability `files-not-read-news`): right after its welcome, then
//! whenever what `Status` would say differs from what it last told that
//! connection ([`Daemon::tell_files_not_read`]).
//!
//! Only the chat relay's lists change while a daemon runs (a chat found a
//! later release's or damaged at a later read, or forgotten as its session
//! ends), so its news is what is waited on; every other kind's is fixed
//! before the first connection.

use crate::{Conn, Daemon, TaskGuard};
use std::sync::Arc;
use tokio::sync::{mpsc, watch};
use yori_proto::{FileLeftAlone, FileSetAside, FilesNotRead, ServerMsg, capability};

impl Daemon {
    /// Each kind of file it left alone, and why, its histories' and its
    /// chats' included; and each file it found damaged and set aside, of
    /// every kind it reads, and where its copy went.
    pub(crate) fn files_not_read(&self) -> FilesNotRead {
        FilesNotRead { left_alone: self.left_alone(), set_aside: self.set_aside() }
    }

    /// Tell `conn` the files not read now, and again each time they differ
    /// from what it was told last, until the task this returns is dropped:
    /// only an Owner of the machine whose client listed
    /// `files-not-read-news`. The first is queued before this returns, so
    /// before the answer to anything the connection asks.
    pub(crate) async fn tell_files_not_read(self: &Arc<Self>, conn: &Conn) -> Option<TaskGuard> {
        if !conn.grant.owns_machine() || !conn.listed(capability::FILES_NOT_READ_NEWS) {
            return None;
        }
        let me = Arc::downgrade(self);
        let now = move || me.upgrade().map(|daemon| daemon.files_not_read());
        tell(conn.out.clone(), self.chat_relays.files_changes(), now).await
    }

    fn left_alone(&self) -> Vec<FileLeftAlone> {
        let mut left = self.left_alone.lock().unwrap().clone();
        left.extend(self.history.left_alone());
        left.extend(self.chat_relays.left_alone());
        left.into_iter().collect()
    }

    fn set_aside(&self) -> Vec<FileSetAside> {
        let mut aside: Vec<FileSetAside> = self.identity.set_aside().into_iter().collect();
        aside.extend(self.set_aside.lock().unwrap().iter().cloned());
        aside.extend(self.history.set_aside());
        aside.extend(self.chat_relays.set_aside());
        aside
    }
}

/// Tell `out` what `now` gives, then again after each of `changes` when it
/// differs from what was told last: an unchanged list tells nothing. Ends
/// once `now` gives nothing (the daemon is gone) or `out` is closed.
async fn tell(
    out: mpsc::Sender<(u16, ServerMsg)>,
    mut changes: watch::Receiver<u64>,
    now: impl Fn() -> Option<FilesNotRead> + Send + 'static,
) -> Option<TaskGuard> {
    let first = now()?;
    out.send((0, ServerMsg::FilesNotRead(first.clone()))).await.ok()?;
    Some(TaskGuard::spawn(async move {
        let mut told = first;
        while changes.changed().await.is_ok() {
            let Some(lists) = now() else { return };
            if lists == told {
                continue;
            }
            if out.send((0, ServerMsg::FilesNotRead(lists.clone()))).await.is_err() {
                return;
            }
            told = lists;
        }
    }))
}

#[cfg(test)]
mod tests;
