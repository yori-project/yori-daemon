//! A connected channel, and what the attachment's task sends on it.

use super::{CLOSED_WAIT, Open};
use crate::v17::link::Link;
use bytes::Bytes;
use std::sync::Arc;
use tokio::sync::mpsc;
use yori_proto::{ClientMsg, ServerMsg};

/// Grant `channel` `bytes` of credit back.
pub(super) async fn grant(channel: &Channel, bytes: u64) {
    if bytes > 0 {
        let credit = ClientMsg::Credit { bytes: u32::try_from(bytes).unwrap_or(u32::MAX) };
        let _ = channel.link.send(channel.number, &credit).await;
    }
}

/// A connected channel: the connection, its number, what it reads, and
/// what the terminal was attached as on it.
pub(super) struct Channel {
    pub(super) link: Arc<Link>,
    pub(super) number: u16,
    pub(super) inbox: mpsc::UnboundedReceiver<ServerMsg>,
    pub(super) key: String,
}

/// Send `keys` on `channel`, one `Input` message each, ahead of bulk traffic.
pub(super) async fn send_keys(channel: &Channel, keys: Vec<Bytes>) {
    for bytes in keys {
        // A connection that ended says so on the inbox next.
        let _ = channel.link.send_urgent(channel.number, &ClientMsg::Input(bytes)).await;
    }
}

/// Close `channel`, as the attachment's task does.
pub(super) async fn close(open: &Open, channel: &Channel) {
    channel.link.close(channel.number, &channel.key).await;
    open.set(None);
}

/// Close `channel` and wait for the daemon's `Closed` (at most
/// [`CLOSED_WAIT`]): a process about to exit detaches this way.
pub(super) async fn close_and_wait(open: &Open, channel: &mut Channel) {
    close(open, channel).await;
    let closed = async {
        while let Some(msg) = channel.inbox.recv().await {
            if matches!(msg, ServerMsg::Closed) {
                return;
            }
        }
    };
    let _ = tokio::time::timeout(CLOSED_WAIT, closed).await;
}
