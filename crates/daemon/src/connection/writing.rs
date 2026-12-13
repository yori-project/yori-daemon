//! A connection's writer: everything it is sent, one frame at a time, as
//! its major says each.

use super::FLUSH;
use crate::Log;
use crate::log::log;
use crate::speech::{Said, Speech};
use bytes::Bytes;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use tokio::io::AsyncWrite;
use tokio::sync::{mpsc, oneshot};
use yori_proto::{self as proto, ServerMsg};

/// Output payloads up to this size are scheduled ahead of bulk transfers
/// and large output floods so interactive keystroke echoes never queue
/// behind another channel's traffic.
const INTERACTIVE_OUTPUT: usize = 4 * 1024;

/// Maximum frames drained into the per-channel scheduler before writing the
/// next frame, bounding memory while giving interactive channels room to
/// overtake queued bulk frames.
const DRAIN_BATCH: usize = 64;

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
    let mut sched = Scheduler::default();
    loop {
        if !drain_answers(&mut wr, &mut queues.answers).await {
            break;
        }
        sched.drain_ready(&mut queues.out);
        if let Some((channel, msg)) = sched.pop() {
            if !write_one(&mut wr, (channel, &msg), speech, &who).await {
                break;
            }
            continue;
        }
        if let Some(token) = sched.flush.take() {
            if let Some(done) = queues.flushes.lock().unwrap().remove(&token) {
                let _ = done.send(());
            }
            continue;
        }
        let next = tokio::select! {
            biased;
            Some(frame) = queues.answers.recv() => {
                if proto::send_frame(&mut wr, frame).await.is_err() {
                    break;
                }
                continue;
            }
            next = queues.out.recv() => next,
        };
        let Some((channel, msg)) = next else { break };
        sched.push(channel, msg);
    }
}

/// Write any already-queued immediate reader answers before the next
/// scheduled message. Returns `false` if writing failed.
async fn drain_answers<W: AsyncWrite + Unpin>(wr: &mut proto::Writer<W>, answers: &mut mpsc::Receiver<Bytes>) -> bool {
    while let Ok(frame) = answers.try_recv() {
        if proto::send_frame(wr, frame).await.is_err() {
            return false;
        }
    }
    true
}

/// Per-channel FIFO scheduler with two round-robin tiers: interactive
/// (control messages and small terminal output) ahead of bulk (`History`,
/// `Screen`, `Data`, `ExecOutput`, and large output chunks). Preserves
/// strict FIFO order within every channel and exact `FLUSH` barriers.
#[derive(Default)]
struct Scheduler {
    queues: BTreeMap<u16, VecDeque<ServerMsg>>,
    interactive: VecDeque<u16>,
    bulk: VecDeque<u16>,
    queued: usize,
    flush: Option<u64>,
}

impl Scheduler {
    fn drain_ready(&mut self, out: &mut mpsc::Receiver<(u16, ServerMsg)>) {
        while self.flush.is_none() && self.queued < DRAIN_BATCH {
            let Ok((channel, msg)) = out.try_recv() else { break };
            self.push(channel, msg);
        }
    }

    fn push(&mut self, channel: u16, msg: ServerMsg) {
        if channel == FLUSH {
            self.flush = msg.id();
            return;
        }
        let queue = self.queues.entry(channel).or_default();
        let was_empty = queue.is_empty();
        let interactive = was_empty && is_interactive(channel, &msg);
        queue.push_back(msg);
        self.queued += 1;
        if was_empty {
            self.enqueue_channel(channel, interactive);
        }
    }

    fn pop(&mut self) -> Option<(u16, ServerMsg)> {
        let channel = self.interactive.pop_front().or_else(|| self.bulk.pop_front())?;
        let queue = self.queues.get_mut(&channel)?;
        let msg = queue.pop_front()?;
        self.queued -= 1;
        if let Some(next) = queue.front() {
            let interactive = is_interactive(channel, next);
            self.enqueue_channel(channel, interactive);
        } else {
            self.queues.remove(&channel);
        }
        Some((channel, msg))
    }

    fn enqueue_channel(&mut self, channel: u16, interactive: bool) {
        if interactive {
            self.interactive.push_back(channel);
        } else {
            self.bulk.push_back(channel);
        }
    }
}

fn is_interactive(channel: u16, msg: &ServerMsg) -> bool {
    if channel == 0 {
        return true;
    }
    match msg {
        ServerMsg::Output(bytes) => bytes.len() <= INTERACTIVE_OUTPUT,
        ServerMsg::History { .. } | ServerMsg::Screen(_) | ServerMsg::Data(_) | ServerMsg::ExecOutput { .. } => false,
        _ => true,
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

#[cfg(test)]
mod tests;
