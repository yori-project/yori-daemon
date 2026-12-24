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

/// Output payloads up to this size go ahead of the bulk transfers and
/// large output other channels have waiting, so a keystroke's echo waits
/// only for what was queued before a message that keeps its place.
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
            if channel == FLUSH {
                tell_flushed(&queues.flushes, &msg);
            } else if !write_one(&mut wr, (channel, &msg), speech, &who).await {
                break;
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

/// Tell who waits for `mark` that everything queued before it is written.
fn tell_flushed(flushes: &Flushes, mark: &ServerMsg) {
    let waiting = mark.id().and_then(|token| flushes.lock().unwrap().remove(&token));
    if let Some(done) = waiting {
        let _ = done.send(());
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

/// The order queued messages are written in. A terminal's small output goes
/// ahead of the bulk other channels have waiting, and those take turns.
/// Each channel's own messages stay in order, and every message that isn't
/// a stream's bytes ([`is_stream`]) keeps its place among all of them:
/// nothing passes it, and it passes nothing. A client is told of a
/// terminal's end in its sessions before the terminal's channel says it,
/// and nothing follows why it was hung up on.
#[derive(Default)]
struct Scheduler {
    queues: BTreeMap<u16, VecDeque<ServerMsg>>,
    interactive: VecDeque<u16>,
    bulk: VecDeque<u16>,
    queued: usize,
    /// The message that keeps its place, once all queued before it is
    /// written. Nothing after it is taken until then.
    in_place: Option<(u16, ServerMsg)>,
}

impl Scheduler {
    fn drain_ready(&mut self, out: &mut mpsc::Receiver<(u16, ServerMsg)>) {
        while self.in_place.is_none() && self.queued < DRAIN_BATCH {
            let Ok((channel, msg)) = out.try_recv() else { break };
            self.push(channel, msg);
        }
    }

    /// Queue `msg`. Never called while one that keeps its place waits.
    fn push(&mut self, channel: u16, msg: ServerMsg) {
        if !is_stream(&msg) {
            self.in_place = Some((channel, msg));
            return;
        }
        let queue = self.queues.entry(channel).or_default();
        queue.push_back(msg);
        self.queued += 1;
        if queue.len() == 1 {
            self.enqueue_channel(channel);
        }
    }

    fn pop(&mut self) -> Option<(u16, ServerMsg)> {
        self.pop_stream().or_else(|| self.in_place.take())
    }

    fn pop_stream(&mut self) -> Option<(u16, ServerMsg)> {
        let channel = self.interactive.pop_front().or_else(|| self.bulk.pop_front())?;
        let queue = self.queues.get_mut(&channel)?;
        let msg = queue.pop_front()?;
        self.queued -= 1;
        if queue.is_empty() {
            self.queues.remove(&channel);
        } else {
            self.enqueue_channel(channel);
        }
        Some((channel, msg))
    }

    /// Give `channel` its next turn, by what it has waiting first.
    fn enqueue_channel(&mut self, channel: u16) {
        let first = self.queues.get(&channel).and_then(VecDeque::front);
        match first {
            Some(ServerMsg::Output(bytes)) if bytes.len() <= INTERACTIVE_OUTPUT => self.interactive.push_back(channel),
            _ => self.bulk.push_back(channel),
        }
    }
}

/// Whether `msg` is only bytes of its channel's stream, which mean the same
/// whatever other channels were sent before them.
fn is_stream(msg: &ServerMsg) -> bool {
    matches!(
        msg,
        ServerMsg::Output(_)
            | ServerMsg::History { .. }
            | ServerMsg::Screen(_)
            | ServerMsg::Data(_)
            | ServerMsg::ExecOutput { .. }
    )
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
