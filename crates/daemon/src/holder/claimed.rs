//! The connection of the daemon that claimed this holder: its terminals
//! and limits first, then each of its messages until it ends.

use super::output::{Watching, adopt_hold};
use super::{Holder, exec};
use crate::TaskGuard;
use crate::log::{Log, log};
use anyhow::Result;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use yori_proto::holder::m1::{Received, decode_to_holder, encode_from_holder, pieces};
use yori_proto::holder::{self as hp, FromHolder};
use yori_proto::{recv_frame, send_frame};

impl Holder {
    /// Serve the daemon that claimed this holder until its connection
    /// ends, or the holder is done.
    pub(super) async fn serve_claimed<R, W>(self: &Arc<Self>, mut rd: hp::Reader<R>, wr: hp::Writer<W>) -> Result<()>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        // The execs this connection starts end with it, however it ends.
        let conn = self.connections.fetch_add(1, Ordering::Relaxed);
        let _execs = EndExecs { holder: self.clone(), conn };
        let (out, _writer) = spawn_writer(wr, self.log.clone());
        let mut claimed = Claimed::new(self, conn, out);
        for piece in pieces(self.list()) {
            claimed.out.send(piece).await?;
        }
        claimed.out.send(FromHolder::Limits(self.limits())).await?;
        let mut finished = self.finished.subscribe();
        let mut hits = self.limits_changed.subscribe();
        loop {
            match next(&mut rd, &mut finished, &mut hits, claimed.hold_ends).await? {
                Next::Ended => return Ok(()),
                Next::CapHit => claimed.out.send(FromHolder::Limits(self.limits())).await?,
                Next::HoldEnded => claimed.end_hold(),
                Next::Frame(frame) => self.received(&frame, &mut claimed).await?,
            }
        }
    }

    /// A frame from the daemon: its message handled, a later release's
    /// passed over, one refused logged. An error ends the connection.
    async fn received(self: &Arc<Self>, frame: &[u8], claimed: &mut Claimed) -> Result<()> {
        match decode_to_holder(frame)? {
            Received::Message(msg) => {
                self.handle(msg, claimed.conn, &claimed.out, &mut claimed.pumps, &claimed.first).await
            }
            // A later release's: what it sends a holder of this one is only
            // ever what this one's capabilities say it reads.
            Received::Unknown => Ok(()),
            Received::Refused(why) => {
                log!(self.log, "yori holder: a message from the daemon was refused: {why}");
                Ok(())
            }
        }
    }
}

/// Wait for what happens next on a claimed connection: a frame from the
/// daemon, its end or the holder's, a terminal hitting its cap, or the
/// hold on the terminals found on connecting running out at `hold_ends`.
async fn next<R: AsyncRead + Unpin>(
    rd: &mut hp::Reader<R>,
    finished: &mut watch::Receiver<bool>,
    hits: &mut watch::Receiver<()>,
    hold_ends: Option<Instant>,
) -> Result<Next> {
    Ok(tokio::select! {
        frame = recv_frame(rd) => frame?.map_or(Next::Ended, Next::Frame),
        _ = finished.wait_for(|done| *done) => Next::Ended,
        Ok(()) = hits.changed() => Next::CapHit,
        _ = tokio::time::sleep_until(hold_ends.unwrap_or_else(Instant::now)), if hold_ends.is_some() => Next::HoldEnded,
    })
}

/// What happened next on a claimed connection.
enum Next {
    Frame(bytes::Bytes),
    /// The daemon hung up, or the holder is done.
    Ended,
    /// A terminal hit its process cap.
    CapHit,
    /// The hold on the terminals found on connecting ran out.
    HoldEnded,
}

/// A claimed connection's state.
struct Claimed {
    conn: u64,
    out: mpsc::Sender<FromHolder>,
    pumps: BTreeMap<u64, TaskGuard>,
    /// The first watch of each terminal, until the daemon watches it: the
    /// terminals found on connecting, and each one this connection spawns
    /// (`Watching::spawned`). Dropped with the connection, which frees the
    /// programs.
    first: Arc<std::sync::Mutex<BTreeMap<u64, Watching>>>,
    adopted: Vec<u64>,
    hold_ends: Option<Instant>,
}

impl Claimed {
    /// From now until this daemon watches them (after a planned restart,
    /// the new daemon), the holder's terminals are held back from the
    /// oldest output still kept, so none of it is overwritten in between:
    /// a program waits instead. Each daemon's `Watch` replaces the hold,
    /// and its `Release` (a terminal it can't show) ends it; one it
    /// neither watches nor releases runs on after `adopt_hold` (a daemon
    /// that hangs), and all of them do if it hangs up.
    fn new(holder: &Holder, conn: u64, out: mpsc::Sender<FromHolder>) -> Claimed {
        let first: BTreeMap<u64, Watching> =
            holder.terminals.lock().unwrap().iter().map(|(id, t)| (*id, Watching::start(t, 0))).collect();
        let adopted: Vec<u64> = first.keys().copied().collect();
        let hold_ends = (!adopted.is_empty()).then(|| Instant::now() + adopt_hold());
        Claimed { conn, out, pumps: BTreeMap::new(), first: Arc::new(std::sync::Mutex::new(first)), adopted, hold_ends }
    }

    /// Terminals found on connecting that it hasn't watched by now run on
    /// without it.
    fn end_hold(&mut self) {
        let mut first = self.first.lock().unwrap();
        for id in &self.adopted {
            first.remove(id);
        }
        self.hold_ends = None;
    }
}

/// Holder output chunks up to this size are scheduled ahead of bulk output
/// and exec floods so an interactive terminal's echo never stalls behind a
/// noisy sibling terminal.
const INTERACTIVE_OUTPUT: usize = 4 * 1024;

/// Maximum frames drained into the per-lane holder scheduler per write turn.
const DRAIN_BATCH: usize = 64;

/// The task that writes what the holder says to the daemon, keeping strict
/// FIFO order per terminal/exec while letting interactive terminal echoes
/// overtake bulk output floods. A message past the frame limit ends the
/// connection, said in `log`: the daemon must never miss one and hear the next.
fn spawn_writer<W>(mut wr: hp::Writer<W>, log: Log) -> (mpsc::Sender<FromHolder>, TaskGuard)
where
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (out, mut outbox) = mpsc::channel::<FromHolder>(64);
    let writer = TaskGuard::spawn(async move {
        let mut sched = HolderScheduler::default();
        loop {
            sched.drain_ready(&mut outbox);
            let msg = match sched.pop() {
                Some(msg) => msg,
                None => match outbox.recv().await {
                    Some(msg) => {
                        sched.push(msg);
                        sched.drain_ready(&mut outbox);
                        let Some(next) = sched.pop() else { continue };
                        next
                    }
                    None => return,
                },
            };
            let frame = encode_from_holder(msg);
            if frame.len() > hp::MAX_FRAME {
                let size = frame.len();
                log!(
                    log,
                    "yori holder: a message of {size} bytes is past the frame limit, so the daemon's connection ends"
                );
                return;
            }
            if send_frame(&mut wr, frame.into()).await.is_err() {
                return;
            }
        }
    });
    (out, writer)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum LaneKey {
    Control,
    Terminal(u64),
    Exec(u64),
}

#[derive(Default)]
struct HolderScheduler {
    queues: BTreeMap<LaneKey, VecDeque<FromHolder>>,
    interactive: VecDeque<LaneKey>,
    bulk: VecDeque<LaneKey>,
    queued: usize,
}

impl HolderScheduler {
    fn drain_ready(&mut self, outbox: &mut mpsc::Receiver<FromHolder>) {
        while self.queued < DRAIN_BATCH {
            let Ok(msg) = outbox.try_recv() else { break };
            self.push(msg);
        }
    }

    fn push(&mut self, msg: FromHolder) {
        let lane = lane_of(&msg);
        let queue = self.queues.entry(lane).or_default();
        let was_empty = queue.is_empty();
        let interactive = was_empty && is_interactive(&msg);
        queue.push_back(msg);
        self.queued += 1;
        if was_empty {
            self.enqueue(lane, interactive);
        }
    }

    fn pop(&mut self) -> Option<FromHolder> {
        let lane = self.interactive.pop_front().or_else(|| self.bulk.pop_front())?;
        let queue = self.queues.get_mut(&lane)?;
        let msg = queue.pop_front()?;
        self.queued -= 1;
        if let Some(next) = queue.front() {
            let interactive = is_interactive(next);
            self.enqueue(lane, interactive);
        } else {
            self.queues.remove(&lane);
        }
        Some(msg)
    }

    fn enqueue(&mut self, lane: LaneKey, interactive: bool) {
        if interactive {
            self.interactive.push_back(lane);
        } else {
            self.bulk.push_back(lane);
        }
    }
}

fn lane_of(msg: &FromHolder) -> LaneKey {
    match msg {
        FromHolder::Output { id, .. }
        | FromHolder::Exited { id, .. }
        | FromHolder::Wrote { id, .. }
        | FromHolder::Program { id, .. }
        | FromHolder::Folder { id, .. }
        | FromHolder::InputMode { id, .. } => LaneKey::Terminal(*id),
        FromHolder::ExecOutput { id, .. } | FromHolder::ExecEnded { id, .. } => LaneKey::Exec(*id),
        FromHolder::Terminals { .. }
        | FromHolder::CheckedPasted { .. }
        | FromHolder::Busy
        | FromHolder::Started { .. }
        | FromHolder::SpawnFailed { .. }
        | FromHolder::Limits(_) => LaneKey::Control,
    }
}

fn is_interactive(msg: &FromHolder) -> bool {
    match msg {
        FromHolder::Output { bytes, .. } => bytes.len() <= INTERACTIVE_OUTPUT,
        FromHolder::ExecOutput { .. } | FromHolder::ExecEnded { .. } | FromHolder::Busy => false,
        FromHolder::Wrote { .. }
        | FromHolder::CheckedPasted { .. }
        | FromHolder::Program { .. }
        | FromHolder::Folder { .. }
        | FromHolder::InputMode { .. }
        | FromHolder::Exited { .. }
        | FromHolder::Terminals { .. }
        | FromHolder::Started { .. }
        | FromHolder::SpawnFailed { .. }
        | FromHolder::Limits(_) => true,
    }
}

/// Ends the execs of daemon connection `conn` when it is dropped: when that
/// connection ends, however it ends.
struct EndExecs {
    holder: Arc<Holder>,
    conn: u64,
}

impl Drop for EndExecs {
    fn drop(&mut self) {
        let abandoned: Vec<super::StartingSpawn> = {
            let mut starting = self.holder.starting.lock().unwrap();
            let ids: Vec<u64> =
                starting.iter().filter_map(|(&id, entry)| (entry.conn == self.conn).then_some(id)).collect();
            ids.into_iter().filter_map(|id| starting.remove(&id)).collect()
        };
        for entry in abandoned {
            entry.cancel.store(true, Ordering::Release);
            if let Some(task) = entry.task {
                task.abort();
            }
        }
        for terminal in self.holder.terminals.lock().unwrap().values() {
            terminal.admission.lock().unwrap().revoke();
        }
        let execs: Vec<Arc<exec::Exec>> =
            self.holder.execs.lock().unwrap().values().filter(|e| e.conn == self.conn).cloned().collect();
        for e in execs {
            if tokio::runtime::Handle::try_current().is_ok() {
                e.kill();
            }
        }
    }
}

#[cfg(test)]
mod tests;
