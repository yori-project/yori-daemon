//! Exec, files and put: what an Owner of the machine
//! (or, for put, a terminal's driver) may do on it without a terminal.
//!
//! The daemon decides each one by the connection's grant (D18), never by
//! anything the client says. A refusal is an `Error` with the request's id
//! on channel 0 that changes nothing, and one about a session or terminal
//! the grant doesn't show says only what it says of one that doesn't exist.
//! A listing or a read that finds nothing at its path says so as a value
//! (`Refusal::NotThere`) to a client that lists `not-there`; to one that
//! lists `file-ops`, whatever stops a read, a write or a change of files is
//! a value where there is one (`refusals`).
//!
//! An exec, a read, a write and a put each run on a **channel of their
//! own** (D19), opened as `Attach` opens one: its first message answers the
//! request; its bytes flow under the channel's credit (an exec's output and
//! a read's bytes are sent only while they fit in the client's credit,
//! waiting for it otherwise; an upload's `Data` may take only the credit
//! the daemon granted back as it wrote it); one last message ends it, and
//! it waits for `Close`. Closing it before then cancels it: an exec is
//! ended, an upload's partial file removed. Edits, listings and changes of
//! files (`file_ops`) are answered on channel 0.

mod exec;
mod file_ops;
mod reading;
mod refusals;
mod uploading;

use crate::{Channel, Conn, Credit, Daemon, Lane, TaskGuard, files};
use anyhow::{Result, bail};
pub(crate) use file_ops::TREES_DELETED_AT_ONCE;
pub(crate) use reading::ReadUpTo;
use refusals::OwnersOnly;
pub(crate) use refusals::{told_as_a_value, told_nothing_there};
use std::sync::Arc;
use tokio::sync::mpsc;
pub(crate) use uploading::{Uploading, WriteOver};
use yori_proto::{Replace, ServerMsg, Stamp};

impl Daemon {
    /// Only the machine's Owner runs commands and reads and writes files.
    fn owner_only(&self, conn: &Conn, what: &'static str) -> Result<()> {
        if !conn.grant.owns_machine() {
            return Err(OwnersOnly { what }.into());
        }
        Ok(())
    }

    /// Where relative paths start: the user's home.
    fn files_home(&self) -> std::path::PathBuf {
        self.config.places.home.clone()
    }

    /// Open a transfer's channel on `conn`, its first message `first`, run
    /// by `task` from then on (started only once `first` is on its way, so
    /// nothing of it comes before). The channel's number, or an error with
    /// nothing opened.
    async fn open_transfer(
        &self,
        conn: &Conn,
        credit: Arc<Credit>,
        upload: Option<Uploading>,
        first: ServerMsg,
        task: impl FnOnce(u16) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>>,
    ) -> Result<u16> {
        self.open_lane(conn, credit, Lane::Transfer(upload), first, task).await
    }

    /// Open a channel of `lane` on `conn` (a transfer, a pairing), as
    /// [`Daemon::open_transfer`] says.
    pub(crate) async fn open_lane(
        &self,
        conn: &Conn,
        credit: Arc<Credit>,
        lane: Lane,
        first: ServerMsg,
        task: impl FnOnce(u16) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>>,
    ) -> Result<u16> {
        // Requests are handled one at a time, so nothing else opens a channel meanwhile.
        let channel = conn.free_channel()?;
        let open = Channel { lane, credit, _task: None };
        conn.channels.lock().unwrap().insert(channel, open);
        if conn.out.send((channel, first)).await.is_err() {
            conn.close(channel);
            bail!("the connection closed");
        }
        let running = TaskGuard::spawn(task(channel));
        // A channel the client closed meanwhile drops it again at once.
        if let Some(open) = conn.channels.lock().unwrap().get_mut(&channel) {
            open._task = Some(running);
        }
        Ok(channel)
    }

    /// `EditFile`: answered on channel 0.
    pub(crate) async fn edit_file(
        &self,
        conn: &Conn,
        id: u64,
        path: String,
        edits: Vec<Replace>,
        unchanged: Option<Stamp>,
    ) -> Result<ServerMsg> {
        self.owner_only(conn, "edit files")?;
        self.not_handing_over()?;
        let home = self.files_home();
        let file = tokio::task::spawn_blocking(move || files::edit(&path, &home, &edits, unchanged)).await??;
        Ok(ServerMsg::Edited { id, file })
    }

    /// `ListFolder`: answered on channel 0.
    pub(crate) async fn list_folder(&self, conn: &Conn, id: u64, path: String) -> Result<ServerMsg> {
        self.owner_only(conn, "list folders")?;
        self.not_handing_over()?;
        let home = self.files_home();
        let (folder, entries, cut) = tokio::task::spawn_blocking(move || files::list(&path, &home)).await??;
        Ok(ServerMsg::Listing { id, folder, entries, cut })
    }
}

/// Send `msg` on `channel` once it fits in `credit`, waiting for the client
/// to grant more if it doesn't yet. `Err` once the connection is gone.
async fn send_within(
    credit: &Credit,
    out: &mpsc::Sender<(u16, ServerMsg)>,
    channel: u16,
    msg: ServerMsg,
) -> Result<(), ()> {
    let n = msg.credited();
    let mut returned = credit.returned.subscribe();
    loop {
        // Seen before it looks: a grant from now on wakes it.
        returned.borrow_and_update();
        if credit.take(n) {
            return out.send((channel, msg)).await.map_err(|_| ());
        }
        if returned.changed().await.is_err() {
            return Err(());
        }
    }
}
