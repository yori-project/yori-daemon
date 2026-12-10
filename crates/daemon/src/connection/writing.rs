//! A connection's writer: everything it is sent, one frame at a time, as
//! its major says each.

use super::FLUSH;
use crate::Log;
use crate::log::log;
use crate::speech::{Said, Speech};
use bytes::Bytes;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::io::AsyncWrite;
use tokio::sync::{mpsc, oneshot};
use yori_proto::{self as proto, ServerMsg};

/// Who waits for the writer to have written everything queued before a
/// mark, by the mark's token.
pub(crate) type Flushes = Arc<Mutex<BTreeMap<u64, oneshot::Sender<()>>>>;

/// What a connection's writer takes from.
pub(super) struct Queues {
    /// Every message, on its channel: answers, events and each channel's.
    pub(super) out: mpsc::Receiver<(u16, ServerMsg)>,
    /// Answers its reader made in the major's own words.
    pub(super) answers: mpsc::Receiver<Bytes>,
    pub(super) flushes: Flushes,
}

/// Write what `queues` hold to `wr`, as `speech` says each, until the
/// connection's way to its writer goes, or writing fails. `who`: the
/// daemon's log and the connection's id. The reader's answers go first:
/// each was made before anything queued after it (the reader has stopped
/// before the hang-up's reason is queued), so a client that closed its
/// side still gets every answer, and nothing follows that reason.
pub(super) async fn write_out<W: AsyncWrite + Unpin>(
    mut wr: proto::Writer<W>,
    mut queues: Queues,
    speech: Speech,
    who: (Log, u64),
) {
    loop {
        let (channel, msg) = tokio::select! {
            biased;
            Some(frame) = queues.answers.recv() => {
                if proto::send_frame(&mut wr, frame).await.is_err() {
                    break;
                }
                continue;
            }
            next = queues.out.recv() => match next {
                Some(next) => next,
                None => break,
            },
        };
        if channel == FLUSH {
            // Everything queued before it has been written.
            if let Some(done) = msg.id().and_then(|token| queues.flushes.lock().unwrap().remove(&token)) {
                let _ = done.send(());
            }
            continue;
        }
        if !write_one(&mut wr, (channel, &msg), speech, &who).await {
            break;
        }
    }
}

/// Write `msg` on `channel`: whether the connection is still there. One
/// its major doesn't carry is left out and said in the log. One that can't
/// be framed (too big) leaves the connection as it was: it is said
/// (answering its request, if it was a reply), and writing carries on; if
/// even that can't be sent, the connection is gone.
async fn write_one<W: AsyncWrite + Unpin>(
    wr: &mut proto::Writer<W>,
    (channel, msg): (u16, &ServerMsg),
    speech: Speech,
    (log, id): &(Log, u64),
) -> bool {
    let sent = match speech.said(channel, msg) {
        Ok(Said::Frame(frame)) => proto::send_frame(wr, frame).await,
        Ok(Said::NotCarried(why)) => {
            log!(log, "yori: not sending client {id} {}: {why}", msg.kind());
            return true;
        }
        Err(e) => Err(e),
    };
    let Err(e) = sent else { return true };
    log!(log, "yori: couldn't send a message to client {id}: {e:#}");
    let note = ServerMsg::Error { id: msg.id(), message: format!("the daemon couldn't send a message: {e:#}") };
    match speech.said(channel, &note) {
        Ok(Said::Frame(frame)) => proto::send_frame(wr, frame).await.is_ok(),
        Ok(Said::NotCarried(_)) | Err(_) => false,
    }
}
