//! Listing folders and reading files, on protocol version 16
//! (`ListFolder` and `ReadFile`). A listing is a request
//! and its answer on channel 0; a read is a transfer on a channel of its
//! own, its bytes granted credit back as they come, until `ReadEnded`.

use super::Core;
use super::link::Waiter;
use crate::Error;
use crate::files::{Entry, EntryKind, File, Listing, Stamp, Written};
use bytes::{Bytes, BytesMut};
use std::path::PathBuf;
use tokio::sync::{mpsc, oneshot};
use yori_proto::{self as proto, ClientMsg, ServerMsg};

/// A read's channel, just opened: the file as `Reading` said, and what
/// comes on the channel from now on.
pub(crate) struct ReadOpening {
    pub channel: u16,
    pub file: proto::FileInfo,
    pub inbox: mpsc::UnboundedReceiver<ServerMsg>,
}

/// A write's channel, just opened: what comes on the channel from now on.
pub(crate) struct WriteOpening {
    pub channel: u16,
    pub inbox: mpsc::UnboundedReceiver<ServerMsg>,
}

fn entry(e: &proto::Entry) -> Entry {
    Entry {
        name: e.name.clone(),
        kind: match e.kind {
            proto::EntryKind::File => EntryKind::File,
            proto::EntryKind::Folder => EntryKind::Folder,
            proto::EntryKind::Other => EntryKind::Other,
        },
        size: e.size,
        link: e.link,
    }
}

fn stamp(f: &proto::FileInfo) -> Stamp {
    Stamp {
        size: f.size,
        modified: (f.modified.secs, f.modified.nanos),
        inode: f.inode,
        changed: (f.changed.secs, f.changed.nanos),
    }
}

fn proto_stamp(s: Stamp) -> proto::Stamp {
    proto::Stamp {
        size: s.size,
        modified: proto::Modified { secs: s.modified.0, nanos: s.modified.1 },
        inode: s.inode,
        changed: proto::Modified { secs: s.changed.0, nanos: s.changed.1 },
    }
}

/// Closes a transfer channel when dropped, whether it finished, failed or was cancelled.
struct Closing {
    link: std::sync::Arc<super::Link>,
    channel: u16,
    key: String,
}

impl Drop for Closing {
    fn drop(&mut self) {
        self.link.mark_closing(&self.key);
        self.link.close_soon(self.channel);
    }
}

/// A path for the wire: valid UTF-8 (the protocol's paths are strings).
pub(super) fn wire_path(path: &std::path::Path) -> Result<String, Error> {
    path.to_str().map(str::to_string).ok_or_else(|| Error::NotAnswered(format!("the path {path:?} isn't valid UTF-8")))
}

/// What a listing's or a read's refusal as a value says: nothing at the
/// path, as the daemon told it. Any other case refuses no listing or read,
/// so it isn't an answer to one.
pub(super) fn refused(refusal: proto::Refusal) -> Error {
    match refusal {
        proto::Refusal::NotThere { path } => Error::NotThere(PathBuf::from(path)),
        other => Error::NotAnswered(format!("the daemon refused it with what refuses no listing or read: {other:?}")),
    }
}

impl Core {
    /// `ListFolder`: the folder at `path` (absolute, or relative to the
    /// daemon's home; empty for home itself).
    pub async fn list_folder(&self, path: &std::path::Path) -> Result<Listing, Error> {
        // Home itself is `.` on the wire: the daemon takes no empty path.
        let path = if path.as_os_str().is_empty() { ".".to_string() } else { wire_path(path)? };
        match self.ask(|id| ClientMsg::ListFolder { id, path }).await? {
            ServerMsg::Listing { folder, entries, cut, .. } => {
                Ok(Listing { folder: PathBuf::from(folder), entries: entries.iter().map(entry).collect(), cut })
            }
            ServerMsg::Refused { refusal, .. } => Err(refused(refusal)),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    /// `ReadFile`: the file at `path`, whole or its first `MAX_READ` bytes.
    /// Each piece is granted its credit back as it comes, and the channel
    /// closed at the end, or when this is dropped (cancelling the read).
    pub async fn read_file(&self, path: &std::path::Path) -> Result<File, Error> {
        let path = wire_path(path)?;
        let link = self.current()?;
        let id = self.id();
        let (reply, opened) = oneshot::channel();
        link.waiting.lock().unwrap().insert(id, Waiter::Read { reply });
        if let Err(e) = link.send(0, &ClientMsg::ReadFile { id, path }).await {
            link.waiting.lock().unwrap().remove(&id);
            return Err(e);
        }
        let ReadOpening { channel, file, mut inbox } = opened.await.map_err(|_| Error::Disconnected)??;
        let key = format!("read on channel {channel}");
        let _closing = Closing { link: link.clone(), channel, key };
        let mut bytes = BytesMut::new();
        loop {
            let Some(msg) = inbox.recv().await else { return Err(Error::Disconnected) };
            match msg {
                ServerMsg::Data(piece) => {
                    let credit = u32::try_from(ServerMsg::Data(piece.clone()).credited()).unwrap_or(u32::MAX);
                    if bytes.len() as u64 + piece.len() as u64 > proto::MAX_READ {
                        return Err(Error::NotAnswered("the daemon sent more of the file than a read may have".into()));
                    }
                    bytes.extend_from_slice(&piece);
                    link.send(channel, &ClientMsg::Credit { bytes: credit }).await?;
                }
                ServerMsg::ReadEnded { cut } => {
                    return Ok(File {
                        path: PathBuf::from(&file.path),
                        size: file.size,
                        stamp: stamp(&file),
                        bytes: bytes.freeze(),
                        cut,
                    });
                }
                ServerMsg::Failed { message } => return Err(Error::Refused(message)),
                ServerMsg::Closed => return Err(Error::Disconnected),
                // A message on its channel that couldn't be read: the file
                // can't be whole.
                ServerMsg::Error { id: None, message } => return Err(Error::NotAnswered(message)),
                _ => {}
            }
        }
    }

    /// `WriteFile`: write `bytes` to `path` atomically, only if `unchanged`
    /// matches when given. Bytes stream within the channel's granted credit.
    pub async fn write_file(
        &self,
        path: &std::path::Path,
        bytes: Bytes,
        unchanged: Option<Stamp>,
    ) -> Result<Written, Error> {
        let size = bytes.len() as u64;
        if size > proto::MAX_WRITE {
            return Err(Error::NotAnswered(format!("file is bigger than {} bytes", proto::MAX_WRITE)));
        }
        let path = wire_path(path)?;
        let link = self.current()?;
        let id = self.id();
        let (reply, opened) = oneshot::channel();
        link.waiting.lock().unwrap().insert(id, Waiter::Write { reply });
        let ask = ClientMsg::WriteFile { id, path, size, unchanged: unchanged.map(proto_stamp) };
        if let Err(e) = link.send(0, &ask).await {
            link.waiting.lock().unwrap().remove(&id);
            return Err(e);
        }
        let WriteOpening { channel, inbox } = opened.await.map_err(|_| Error::Disconnected)??;
        let key = format!("write on channel {channel}");
        let _closing = Closing { link: link.clone(), channel, key };
        stream_upload(&link, channel, inbox, &bytes).await
    }
}

/// Stream `bytes` over `channel` within flow-control credit until `Written`.
async fn stream_upload(
    link: &super::Link,
    channel: u16,
    mut inbox: mpsc::UnboundedReceiver<ServerMsg>,
    bytes: &Bytes,
) -> Result<Written, Error> {
    let mut credit = i64::from(proto::CHANNEL_CREDIT);
    let mut offset = 0usize;
    loop {
        send_within_credit(link, channel, bytes, &mut offset, &mut credit).await?;
        let Some(msg) = inbox.recv().await else { return Err(Error::Disconnected) };
        match msg {
            ServerMsg::Credit { bytes: granted } => credit += i64::from(granted),
            ServerMsg::Written { file } => {
                return Ok(Written { path: PathBuf::from(&file.path), size: file.size, stamp: stamp(&file) });
            }
            ServerMsg::Failed { message } => return Err(Error::Refused(message)),
            ServerMsg::Closed => return Err(Error::Disconnected),
            ServerMsg::Error { id: None, message } => return Err(Error::NotAnswered(message)),
            _ => {}
        }
    }
}

/// Send as many chunks of `bytes` from `offset` as `credit` allows.
async fn send_within_credit(
    link: &super::Link,
    channel: u16,
    bytes: &Bytes,
    offset: &mut usize,
    credit: &mut i64,
) -> Result<(), Error> {
    while *offset < bytes.len() {
        let end = (*offset + proto::DATA_CHUNK).min(bytes.len());
        let cost = i64::try_from(proto::credit_for(end - *offset)).unwrap_or(i64::MAX);
        if cost > *credit {
            break;
        }
        *credit -= cost;
        link.send(channel, &ClientMsg::Data(bytes.slice(*offset..end))).await?;
        *offset = end;
    }
    Ok(())
}
