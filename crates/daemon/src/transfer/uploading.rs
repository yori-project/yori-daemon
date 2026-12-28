//! `WriteFile` and `Put`: an upload's bytes come on a channel of its own,
//! each granted back once written, and the file is put in place once they
//! all have.

use super::refusals::refusal_of;
use crate::{Conn, Credit, Daemon, files};
use anyhow::{Context as _, Result, bail};
use bytes::Bytes;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt as _;
use tokio::sync::mpsc;
use yori_proto::{self as proto, FileInfo, MAX_PUT, MAX_WRITE, ServerMsg, Stamp, capability};

/// How long an upload may go without a byte before it is cancelled (its
/// partial file removed).
const UPLOAD_IDLE: Duration = Duration::from_secs(60);

/// What reaches an upload's task from the connection's reader.
enum Upload {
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

/// What a `WriteFile` may replace.
pub(crate) enum WriteOver {
    /// The file there, if there is one: with a stamp, only if it is still
    /// as that says.
    Any(Option<Stamp>),
    /// Nothing: only a new file is written.
    Nothing,
}

/// Who a put is for, so it is decided again as it ends: the terminal must
/// still be running, and the connection still an Owner of its session or
/// its driver.
struct PutFor {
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

/// An upload begun: its partial file, removed when this is dropped, how
/// big it will be, and whose terminal it is for if it is a put.
struct Begun {
    size: u64,
    upload: files::Upload,
    put_for: Option<PutFor>,
}

impl Daemon {
    /// `WriteFile`: the bytes come on a channel of its own.
    pub(crate) async fn write_file(
        &self,
        conn: &Conn,
        id: u64,
        path: String,
        size: u64,
        over: WriteOver,
    ) -> Result<()> {
        self.owner_only(conn, "write files")?;
        self.not_handing_over()?;
        if size > MAX_WRITE && !conn.listed(capability::FILE_OPS) {
            bail!("{} is too big to write: at most {MAX_WRITE} bytes", crate::bytes(size));
        }
        let home = self.files_home();
        let upload = tokio::task::spawn_blocking(move || match over {
            WriteOver::Any(unchanged) => files::begin_write(&path, &home, unchanged),
            WriteOver::Nothing => files::begin_new(&path, &home),
        })
        .await??;
        self.upload(conn, id, Begun { size, upload, put_for: None }).await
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
        self.upload(conn, id, Begun { size, upload, put_for: Some(put_for) }).await
    }

    /// An upload's channel: `Ready`, then its bytes as the client sends
    /// them, written as they come, each granted back once written; then
    /// `Written` once they have all come and the file is in place (for a
    /// put, only if its terminal is still there).
    async fn upload(&self, conn: &Conn, id: u64, begun: Begun) -> Result<()> {
        let (tx, rx) = mpsc::unbounded_channel();
        let inbound = Credit::new();
        let uploading = Uploading { tx, credit: inbound.clone() };
        let (out, reads_refusals) = (conn.out.clone(), conn.listed(capability::FILE_OPS));
        let task = move |channel| -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(run_upload(Receiving { rx, inbound, out, channel }, begun, reads_refusals))
        };
        self.open_transfer(conn, Credit::new(), Some(uploading), ServerMsg::Ready { id }, task).await.map(|_| ())
    }
}

/// An upload's channel, as its task sees it.
struct Receiving {
    rx: mpsc::UnboundedReceiver<Upload>,
    inbound: Arc<Credit>,
    out: mpsc::Sender<(u16, ServerMsg)>,
    channel: u16,
}

enum Received {
    All,
    /// The channel was closed first.
    Closed,
}

/// Receive an upload and put it in place: `Written`, or `Failed` with
/// nothing written, its reason as a value too where there is one and the
/// client reads it (`reads_refusals`). A channel closed before then
/// removes the partial file.
async fn run_upload(mut receiving: Receiving, begun: Begun, reads_refusals: bool) {
    let ended = match receiving.receive(&begun).await {
        Ok(Received::Closed) => return,
        Ok(Received::All) => put_in_place(begun).await,
        Err(e) => {
            // The partial file goes before the client is told.
            drop(begun);
            Err(e)
        }
    };
    let end = match ended {
        Ok(file) => ServerMsg::Written { file },
        Err(e) => {
            let refusal = if reads_refusals { refusal_of(&e) } else { None };
            ServerMsg::Failed { message: format!("{e:#}"), refusal }
        }
    };
    let _ = receiving.out.send((receiving.channel, end)).await;
}

async fn put_in_place(begun: Begun) -> Result<FileInfo> {
    // Decided again now: the terminal still runs, and they may still put.
    if let Some(put_for) = &begun.put_for {
        put_for.still_allowed()?;
    }
    tokio::task::spawn_blocking(move || files::finish(begun.upload)).await?
}

impl Receiving {
    /// Write the upload's bytes as they come, granting each back once
    /// written, until all it said have.
    async fn receive(&mut self, begun: &Begun) -> Result<Received> {
        // Written through a copy of its descriptor; the upload (whose drop
        // removes the partial file) is put in place once every byte is.
        let copy = begun.upload.file.try_clone().context("writing the file")?;
        let mut writing = tokio::fs::File::from_std(copy);
        let mut left = begun.size;
        while left > 0 {
            let Ok(next) = tokio::time::timeout(UPLOAD_IDLE, self.rx.recv()).await else {
                bail!("no bytes came for {} s: the upload was cancelled", UPLOAD_IDLE.as_secs());
            };
            let bytes = match next {
                None => return Ok(Received::Closed),
                Some(Upload::Overrun) => bail!("the upload sent more than its credit allows"),
                Some(Upload::Bytes(bytes)) => bytes,
            };
            let Some(after) = left.checked_sub(bytes.len() as u64) else {
                bail!("the upload sent more than the {} bytes it said", begun.size);
            };
            left = after;
            writing.write_all(&bytes).await.context("writing the file")?;
            let back = u32::try_from(proto::credit_for(bytes.len())).unwrap_or(u32::MAX);
            self.inbound.grant(back);
            if self.out.send((self.channel, ServerMsg::Credit { bytes: back })).await.is_err() {
                return Ok(Received::Closed);
            }
        }
        writing.flush().await.context("writing the file")?;
        drop(writing.into_std().await);
        Ok(Received::All)
    }
}
