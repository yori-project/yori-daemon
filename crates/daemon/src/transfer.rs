//! Exec, files and put: what an Owner of the machine
//! (or, for put, a terminal's driver) may do on it without a terminal.
//!
//! The daemon decides each one by the connection's grant (D18), never by
//! anything the client says. A refusal is an `Error` with the request's id
//! on channel 0 that changes nothing, and one about a session or terminal
//! the grant doesn't show says only what it says of one that doesn't exist.
//! A listing or a read that finds nothing at its path says so as a value
//! (`Refusal::NotThere`) to a client that lists `not-there`.
//!
//! An exec, a read, a write and a put each run on a **channel of their
//! own** (D19), opened as `Attach` opens one: its first message answers the
//! request; its bytes flow under the channel's credit (an exec's output and
//! a read's bytes are sent only while they fit in the client's credit,
//! waiting for it otherwise; an upload's `Data` may take only the credit
//! the daemon granted back as it wrote it); one last message ends it, and
//! it waits for `Close`. Closing it before then cancels it: an exec is
//! ended, an upload's partial file removed. Edits and listings are small,
//! and answered on channel 0.

mod exec;

use crate::{Channel, Conn, Credit, Daemon, Lane, TaskGuard, files};
use anyhow::{Result, bail};
use bytes::Bytes;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::mpsc;
use yori_proto::{self as proto, DATA_CHUNK, MAX_PUT, MAX_READ, Refusal, Replace, ServerMsg, Stamp, capability};

/// What reaches an upload's task from the connection's reader.
pub(crate) enum Upload {
    Bytes(Bytes),
    /// The client sent more than its credit allowed: the upload fails.
    Overrun,
}

/// An upload's end of its channel, for the connection's reader: where its
/// `Data` goes, within the credit the daemon granted back.
pub(crate) struct Uploading {
    tx: mpsc::UnboundedSender<Upload>,
    credit: Arc<Credit>,
}

impl Uploading {
    /// `Data` on its channel: passed on if it fits in the credit left.
    pub(crate) fn take(&self, bytes: Bytes) {
        let msg = if self.credit.take(proto::credit_for(bytes.len())) { Upload::Bytes(bytes) } else { Upload::Overrun };
        // An upload that has ended takes nothing more.
        let _ = self.tx.send(msg);
    }
}

impl Daemon {
    /// Only the machine's Owner runs commands and reads and writes files.
    fn owner_only(&self, conn: &Conn, what: &str) -> Result<()> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can {what}");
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

    /// `ReadFile`: its bytes on a channel of its own.
    pub(crate) async fn read_file(&self, conn: &Conn, id: u64, path: String) -> Result<()> {
        self.owner_only(conn, "read files")?;
        self.not_handing_over()?;
        let home = self.files_home();
        let opened = tokio::task::spawn_blocking(move || files::open_read(&path, &home)).await?;
        let (file, info) = match opened {
            Ok(opened) => opened,
            Err(e) => {
                let _ = conn.out.send((0, told_not_there(conn, id, e)?)).await;
                return Ok(());
            }
        };
        let credit = Credit::new();
        let (out, sending) = (conn.out.clone(), credit.clone());
        let task = move |channel| -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(run_read(tokio::fs::File::from_std(file), sending, out, channel))
        };
        self.open_transfer(conn, credit, None, ServerMsg::Reading { id, file: info }, task).await.map(|_| ())
    }

    /// `WriteFile`: the bytes come on a channel of its own.
    pub(crate) async fn write_file(
        &self,
        conn: &Conn,
        id: u64,
        path: String,
        size: u64,
        unchanged: Option<Stamp>,
    ) -> Result<()> {
        self.owner_only(conn, "write files")?;
        self.not_handing_over()?;
        let home = self.files_home();
        let upload = tokio::task::spawn_blocking(move || files::begin_write(&path, &home, size, unchanged)).await??;
        self.upload(conn, id, size, upload, None).await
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
        let listed = tokio::task::spawn_blocking(move || files::list(&path, &home)).await?;
        let (folder, entries, cut) = match listed {
            Ok(listed) => listed,
            Err(e) => return told_not_there(conn, id, e),
        };
        Ok(ServerMsg::Listing { id, folder, entries, cut })
    }

    /// `Put`: an Owner, or the terminal's driver, sends a
    /// file to the terminal's private folder, on a channel of its own.
    pub(crate) async fn put(&self, conn: &Conn, id: u64, address: String, name: String, size: u64) -> Result<()> {
        // A terminal the grant doesn't show is refused as one that doesn't exist.
        let t = self.terminal_at(conn, &address)?;
        let role = conn.role_in(&t)?;
        // An exited terminal stays listed, with nobody
        // driving it: said as it is, before who may put.
        if !t.is_running() {
            bail!("{} has ended: files are put only to a running terminal", t.address());
        }
        if !role.is_owner() && !t.is_driven_by(conn.id) {
            bail!("only an owner or the driver of {} can put files there", t.address());
        }
        self.not_handing_over()?;
        files::check_name(&name)?;
        if size > MAX_PUT {
            bail!("{} is too big to put: at most {}", crate::bytes(size), crate::bytes(MAX_PUT));
        }
        let put_for = PutFor { terminal: t.clone(), grant: conn.grant.clone(), conn: conn.id };
        let (base, terminal) = (self.config.places.put.clone(), t.id());
        let upload = tokio::task::spawn_blocking(move || {
            let folder = files::put_folder(&base, terminal)?;
            files::begin_put(folder, &name)
        })
        .await??;
        self.upload(conn, id, size, upload, Some(put_for)).await
    }

    /// An upload's channel: `Ready`, then its bytes as the client sends
    /// them, written as they come, each granted back once written; then
    /// `Written` once all `size` have come and the file is in place (for a
    /// put, only if its terminal is still there).
    async fn upload(
        &self,
        conn: &Conn,
        id: u64,
        size: u64,
        upload: files::Upload,
        put_for: Option<PutFor>,
    ) -> Result<()> {
        let (tx, rx) = mpsc::unbounded_channel();
        let inbound = Credit::new();
        let uploading = Uploading { tx, credit: inbound.clone() };
        let out = conn.out.clone();
        let task = move |channel| -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(run_upload(rx, inbound, out, channel, size, upload, put_for))
        };
        self.open_transfer(conn, Credit::new(), Some(uploading), ServerMsg::Ready { id }, task).await.map(|_| ())
    }
}

/// A listing's or a read's error `e`, answering request `id`: nothing at
/// its path, as a value, where `conn`'s client reads one (its hello listed
/// `not-there`); anything else, or to any other client, `e` itself, said in
/// words. Only a listing and a read make this value: every other request
/// says nothing there in words alone. A path that isn't UTF-8 is words
/// too, so the value's path is always exactly where nothing was.
fn told_not_there(conn: &Conn, id: u64, e: anyhow::Error) -> Result<ServerMsg> {
    let nothing = e.downcast_ref::<files::NotThere>().filter(|_| conn.listed(capability::NOT_THERE));
    match nothing.and_then(|n| n.path.to_str()).map(str::to_owned) {
        Some(path) => Ok(ServerMsg::Refused { id, refusal: Refusal::NotThere { path } }),
        None => Err(e),
    }
}

/// Who a put is for, so it is decided again as it ends: the terminal must
/// still be running, and the connection still an Owner of its session or
/// its driver.
pub(crate) struct PutFor {
    terminal: Arc<crate::terminal::Terminal>,
    grant: crate::Grant,
    conn: u64,
}

impl PutFor {
    fn still_allowed(&self) -> Result<()> {
        let t = &self.terminal;
        if !t.is_running() {
            bail!("{} ended before the file was put", t.address());
        }
        let Some(role) = self.grant.role_in(t.session()) else {
            bail!(
                "you no longer have a role in {}'s session: only an owner or its driver can put files there",
                t.address()
            );
        };
        if !role.is_owner() && !t.is_driven_by(self.conn) {
            bail!("{} is no longer driven by you: only an owner or its driver can put files there", t.address());
        }
        Ok(())
    }
}

/// How long an upload may go without a byte before it is cancelled (its
/// partial file removed).
pub(crate) const UPLOAD_IDLE: Duration = Duration::from_secs(60);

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

/// Send `file`'s bytes on `channel` within its credit, at most
/// [`MAX_READ`] of them, then `ReadEnded` (or `Failed`).
async fn run_read(mut file: tokio::fs::File, credit: Arc<Credit>, out: mpsc::Sender<(u16, ServerMsg)>, channel: u16) {
    let mut buf = vec![0u8; DATA_CHUNK];
    let mut sent: u64 = 0;
    let end = loop {
        let want = usize::try_from(MAX_READ - sent).unwrap_or(DATA_CHUNK).min(DATA_CHUNK);
        if want == 0 {
            // Cut if there is more.
            let mut one = [0u8; 1];
            break match file.read(&mut one).await {
                Ok(n) => ServerMsg::ReadEnded { cut: n > 0 },
                Err(e) => ServerMsg::Failed { message: format!("reading the file: {e}") },
            };
        }
        match file.read(&mut buf[..want]).await {
            Ok(0) => break ServerMsg::ReadEnded { cut: false },
            Ok(n) => {
                sent += n as u64;
                if send_within(&credit, &out, channel, ServerMsg::Data(Bytes::copy_from_slice(&buf[..n])))
                    .await
                    .is_err()
                {
                    return;
                }
            }
            Err(e) => break ServerMsg::Failed { message: format!("reading the file: {e}") },
        }
    };
    let _ = out.send((channel, end)).await;
}

/// Write an upload's bytes as they come, granting each back once written;
/// once all `size` have come, put the file in place (a put only if its
/// terminal hasn't ended meanwhile): `Written`, or `Failed` with nothing
/// written. A channel closed before then removes the partial file.
async fn run_upload(
    mut rx: mpsc::UnboundedReceiver<Upload>,
    inbound: Arc<Credit>,
    out: mpsc::Sender<(u16, ServerMsg)>,
    channel: u16,
    size: u64,
    upload: files::Upload,
    put_for: Option<PutFor>,
) {
    let fail = |message: String| ServerMsg::Failed { message };
    // Written through a copy of its descriptor; `upload` (whose drop
    // removes the partial file) is put in place once every byte is.
    let mut writing = match upload.file.try_clone() {
        Ok(file) => tokio::fs::File::from_std(file),
        Err(e) => {
            let _ = out.send((channel, fail(format!("writing the file: {e}")))).await;
            return;
        }
    };
    let mut got: u64 = 0;
    while got < size {
        let Ok(next) = tokio::time::timeout(UPLOAD_IDLE, rx.recv()).await else {
            let message = format!("no bytes came for {} s: the upload was cancelled", UPLOAD_IDLE.as_secs());
            let _ = out.send((channel, fail(message))).await;
            return;
        };
        let bytes = match next {
            // Closed: the partial file goes with `upload`.
            None => return,
            Some(Upload::Overrun) => {
                let _ = out.send((channel, fail("the upload sent more than its credit allows".into()))).await;
                return;
            }
            Some(Upload::Bytes(bytes)) => bytes,
        };
        got += bytes.len() as u64;
        if got > size {
            let _ = out.send((channel, fail(format!("the upload sent more than the {size} bytes it said")))).await;
            return;
        }
        if let Err(e) = writing.write_all(&bytes).await {
            let _ = out.send((channel, fail(format!("writing the file: {e}")))).await;
            return;
        }
        let back = proto::credit_for(bytes.len());
        inbound.grant(u32::try_from(back).unwrap_or(u32::MAX));
        if out.send((channel, ServerMsg::Credit { bytes: u32::try_from(back).unwrap_or(u32::MAX) })).await.is_err() {
            return;
        }
    }
    if let Err(e) = writing.flush().await {
        let _ = out.send((channel, fail(format!("writing the file: {e}")))).await;
        return;
    }
    drop(writing.into_std().await);
    // Decided again now: the terminal still runs, and they may still put.
    if let Some(Err(e)) = put_for.as_ref().map(PutFor::still_allowed) {
        let _ = out.send((channel, fail(format!("{e:#}")))).await;
        return;
    }
    let end = match tokio::task::spawn_blocking(move || files::finish(upload)).await {
        Ok(Ok(file)) => ServerMsg::Written { file },
        Ok(Err(e)) => fail(format!("{e:#}")),
        Err(e) => fail(format!("{e}")),
    };
    let _ = out.send((channel, end)).await;
}
