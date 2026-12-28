//! `ReadFile`: a file's bytes on a channel of its own, sent within the
//! channel's credit, up to the most the request may have.

use super::send_within;
use crate::{Conn, Credit, Daemon, files};
use anyhow::{Context as _, Result};
use bytes::Bytes;
use std::sync::Arc;
use tokio::io::AsyncReadExt as _;
use tokio::sync::mpsc;
use yori_proto::file_ops::whole_file_most;
use yori_proto::{DATA_CHUNK, MAX_READ, ServerMsg};

/// How much of a file a read sends.
#[derive(Clone, Copy)]
pub(crate) enum ReadUpTo {
    /// At most this many bytes, saying whether there were more.
    Most(u64),
    /// The whole file, as big as it was when opened: one still being
    /// written to ends there too.
    Whole,
}

impl ReadUpTo {
    /// What `ReadFile`'s `max_bytes` asks for, 0 being the whole file.
    pub(crate) fn asked(max_bytes: u64) -> ReadUpTo {
        match max_bytes {
            0 => ReadUpTo::Whole,
            most => ReadUpTo::Most(most),
        }
    }

    /// What a client that asks for no limit gets: every release's first
    /// limit, past which an older one takes the read as broken.
    pub(crate) fn unasked() -> ReadUpTo {
        ReadUpTo::Most(MAX_READ)
    }

    fn most(self, size: u64) -> u64 {
        match self {
            ReadUpTo::Most(most) => most,
            ReadUpTo::Whole => whole_file_most(size),
        }
    }

    /// Whether a read that ended with more in the file, `size` bytes when
    /// it was opened, was cut. A whole read wasn't: what is past its end
    /// was written since. One that said no size may have been.
    fn cut(self, size: u64) -> bool {
        matches!(self, ReadUpTo::Most(_)) || size == 0
    }
}

impl Daemon {
    /// `ReadFile`: its bytes on a channel of its own.
    pub(crate) async fn read_file(&self, conn: &Conn, id: u64, path: String, up_to: ReadUpTo) -> Result<()> {
        self.owner_only(conn, "read files")?;
        self.not_handing_over()?;
        let home = self.files_home();
        let (file, info) = tokio::task::spawn_blocking(move || files::open_read(&path, &home)).await??;
        let credit = Credit::new();
        let (out, sending, size) = (conn.out.clone(), credit.clone(), info.size);
        let task = move |channel| -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(async move {
                let mut file = tokio::fs::File::from_std(file);
                let to = Sending { credit: sending, out: &out, channel };
                let end = match send_file(&mut file, up_to.most(size), &to).await {
                    Ok(Sent::AllOfIt) => ServerMsg::ReadEnded { cut: false },
                    Ok(Sent::TheMost) => ServerMsg::ReadEnded { cut: up_to.cut(size) },
                    Ok(Sent::Gone) => return,
                    Err(e) => ServerMsg::Failed { message: format!("{e:#}"), refusal: None },
                };
                let _ = out.send((channel, end)).await;
            })
        };
        self.open_transfer(conn, credit, None, ServerMsg::Reading { id, file: info }, task).await.map(|_| ())
    }
}

/// A read's channel, and its credit.
struct Sending<'a> {
    credit: Arc<Credit>,
    out: &'a mpsc::Sender<(u16, ServerMsg)>,
    channel: u16,
}

/// How far a read got.
enum Sent {
    /// To the file's end.
    AllOfIt,
    /// To the most it may send, with more in the file.
    TheMost,
    /// Until the connection was gone.
    Gone,
}

/// Send `file`'s bytes within the channel's credit, at most `most` of them.
async fn send_file(file: &mut tokio::fs::File, most: u64, to: &Sending<'_>) -> Result<Sent> {
    let mut buf = vec![0u8; DATA_CHUNK];
    let mut left = most;
    while left > 0 {
        let want = usize::try_from(left).unwrap_or(DATA_CHUNK).min(DATA_CHUNK);
        let n = file.read(&mut buf[..want]).await.context("reading the file")?;
        if n == 0 {
            return Ok(Sent::AllOfIt);
        }
        left -= n as u64;
        let piece = ServerMsg::Data(Bytes::copy_from_slice(&buf[..n]));
        if send_within(&to.credit, to.out, to.channel, piece).await.is_err() {
            return Ok(Sent::Gone);
        }
    }
    let more = file.read(&mut buf[..1]).await.context("reading the file")? > 0;
    Ok(if more { Sent::TheMost } else { Sent::AllOfIt })
}
