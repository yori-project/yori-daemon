//! One connection's life once it has said hello: its reader, its worker and
//! its writer, what each message on a channel is, and what ends the daemon
//! as it closes.

use crate::conn::{Conn, LookingGate, TrustedConn};
use crate::grant::{Grant, MadeFrom, Peer};
use crate::hang_up::tell_why_hung_up;
use crate::log::log;
use crate::served::{self, Served};
use crate::speech::{Heard, Speech};
use crate::task_guard::TaskGuard;
use crate::{Daemon, flush_wait};
use anyhow::{Result, bail};
use bytes::Bytes;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, watch};
use writing::{Flushes, Queues, write_out};
use yori_proto::{self as proto, ClientMsg, ServerMsg, Welcome};

/// The channel number a connection's writer takes as "everything before
/// this has been written" ([`Conn::flushed`]): never a real channel.
pub(crate) const FLUSH: u16 = u16::MAX;

/// What a connection asked for, as it closes: nothing that ends this
/// daemon.
const ASKED_NOTHING: u64 = 0;
/// A handover that ends this daemon once the connection closes.
pub(crate) const ASKED_HANDOVER: u64 = u64::MAX;

/// Does a connection that asked for `asked` ([`ASKED_NOTHING`],
/// [`ASKED_HANDOVER`], or a handover in place's round) end the daemon as
/// it closes, the handover in place in progress being round `now`? One
/// in place only while that very round is in progress: not after its exec
/// failed and the daemon carried on, nor once a later round has begun.
fn ends_the_daemon(asked: u64, now: Option<u64>) -> bool {
    match asked {
        ASKED_NOTHING => false,
        ASKED_HANDOVER => true,
        round => now == Some(round),
    }
}

impl Daemon {
    /// Serve connection `id` once it has said hello, in the major it
    /// speaks (`speech`): legacy and major 1 alike, but for how each
    /// message is read and said. `said`: the name its hello says its person
    /// goes by, and the capabilities it listed. `registering`: it was
    /// let in by the trust store, which may not change until it is
    /// registered for changes (this holds the lock that keeps it so).
    #[allow(clippy::too_many_arguments)] // One call, from serve_admitted.
    pub(crate) async fn serve_as<R, W>(
        self: Arc<Self>,
        rd: proto::Reader<R>,
        mut wr: proto::Writer<W>,
        id: u64,
        (name, capabilities): (String, Vec<String>),
        speech: Speech,
        grant: Grant,
        peer: Peer,
        (path, caller): (Option<yori_net::quic::Path>, MadeFrom),
        registering: Option<tokio::sync::MutexGuard<'_, ()>>,
    ) -> Served<R>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let network = path.is_some();
        let welcome = Welcome { client_id: id, role: grant.most(), capabilities: speech.capabilities() };

        // Everything this connection sends goes through one queue, so the
        // channels' forwarders and the answers to requests never interleave
        // frames. Each channel's output is bounded by its credit.
        let (out, out_rx) = mpsc::channel::<(u16, ServerMsg)>(OUT_QUEUE);
        let flushes: Flushes = Arc::default();
        // Its hangup is watched from now, before it is registered, so a
        // removal made at any moment after (while `Welcome` is written, say)
        // is seen.
        let (hangup_tx, mut hangup) = watch::channel(None);
        let conn = Conn {
            id,
            changing_keys: self.trust.changing_keys.clone(),
            name,
            capabilities: capabilities.into(),
            grant,
            peer,
            out,
            channels: Arc::new(Mutex::new(BTreeMap::new())),
            handed_over: Arc::new(AtomicU64::new(ASKED_NOTHING)),
            subscription: Arc::new(Mutex::new(None)),
            hangup: Arc::new(hangup_tx),
            flushes: flushes.clone(),
            looking: Arc::new(Mutex::new(LookingGate::default())),
            caller,
        };
        self.conns.lock().unwrap().insert(id, conn.clone());
        // Let in by the trust store: changes to it reach this connection,
        // from before it is welcomed (what they send waits in its queue).
        let ended = watch::channel(false);
        if let (Some(_), Peer::Key { key, .. }) = (&registering, peer) {
            let trusted = TrustedConn { key, conn: conn.clone(), ended: ended.1.clone(), path };
            self.trust.let_in.lock().unwrap().insert(id, trusted);
        }
        drop(registering);
        self.stops.before_welcome().await;
        let mut rd = rd;
        // A peer that doesn't read can hold `Welcome` up: hung up on
        // meanwhile, it has [`flush_wait`] more to take it, as anything it is
        // owed, and is ended there if it doesn't. Welcomed, it is ended as
        // any connection is, told why (#231).
        let hung_up_and_waited = async {
            let _ = hangup.wait_for(Option::is_some).await;
            tokio::time::sleep(flush_wait()).await;
        };
        let greeting = speech.welcome(welcome, self.build_said());
        let welcomed = tokio::select! {
            biased;
            sent = async { proto::send_frame(&mut wr, greeting?).await } => sent,
            _ = hung_up_and_waited => Err(anyhow::anyhow!("closed before it was welcomed: it was hung up on")),
        };
        if let Err(e) = welcomed {
            self.trust.let_in.lock().unwrap().remove(&id);
            self.conns.lock().unwrap().remove(&id);
            let cut_off = served::cut_off(&self, conn.hangup.borrow().clone(), network, false);
            ended.0.send_replace(true);
            return Served { ended: Err(e), cut_off, reader: Some(rd) };
        }

        // What the reader answers at once in major 1's own words (a request
        // it doesn't know) goes to the writer beside the queue.
        let (answers, answers_rx) = mpsc::channel::<Bytes>(OUT_QUEUE);
        let queues = Queues { out: out_rx, answers: answers_rx, flushes };
        let mut writer = tokio::spawn(write_out(wr, queues, speech, (self.config.log.clone(), id)));
        // An owner is told what owners are told (the files not read, when
        // its client asked, then the latest release) before anything it
        // asks is answered, and as it changes.
        let telling_release = self.tell_what_owners_are_told(&conn).await;

        // Requests run one at a time, in the order they came, on a task of
        // their own, so a slow one (starting a holder, a handover, `Status`)
        // never holds up the input, credit and control of any channel, which
        // the reader handles as they come.
        let (requests, mut queue) = mpsc::channel::<ClientMsg>(REQUEST_QUEUE);
        let mut worker = {
            let (daemon, conn) = (self.clone(), conn.clone());
            TaskGuard::spawn(async move {
                while let Some(msg) = queue.recv().await {
                    let id = msg.id();
                    if let Err(e) = daemon.request(&conn, msg).await {
                        let _ = conn.out.send((0, conn.refused(id, &e))).await;
                    }
                }
            })
        };
        // Removed before the loop began: never served.
        let mut hung_up = hangup.borrow_and_update().is_some();
        let result = loop {
            if hung_up {
                break Ok(());
            }
            // The framed reader is cancel-safe: a hangup loses no message.
            let got = tokio::select! {
                biased;
                _ = hangup.changed() => {
                    hung_up = true;
                    break Ok(());
                }
                got = proto::recv_frame(&mut rd) => got,
            };
            // What its major can't read, or answers at once, is answered,
            // and the rest go on.
            let got = match got.and_then(|frame| frame.map(|f| speech.heard(&f)).transpose()) {
                Ok(Some(Heard::Message(channel, msg))) => Ok(Some((channel, msg))),
                Ok(Some(Heard::Answered(frame))) => {
                    let _ = answers.send(frame).await;
                    continue;
                }
                Ok(Some(Heard::Unreadable(channel, note) | Heard::Refused(channel, note))) => {
                    let _ = conn.out.send((channel, *note)).await;
                    continue;
                }
                Ok(None) => Ok(None),
                Err(e) => Err(e),
            };
            match got {
                Ok(Some((0, msg))) if msg.is_request() => {
                    if requests.send(msg).await.is_err() {
                        break Ok(());
                    }
                }
                // Which client it is (version 13 to 17's driving coming
                // back, gone with D26): taken and passed over, answering
                // nothing, so a client that still says it is served as ever.
                Ok(Some((0, ClientMsg::Instance { .. }))) => {}
                Ok(Some((channel, msg))) => {
                    let id = msg.id();
                    if let Err(e) = self.handle(&conn, channel, msg).await {
                        let _ = conn.out.send((channel, conn.refused(id, &e))).await;
                    }
                }
                Ok(None) => break Ok(()),
                Err(e) => break Err(e),
            }
        };
        drop((requests, answers));
        if hung_up {
            self.stop_hung_up(&conn, &mut worker).await;
        } else {
            // The requests it sent before hanging up are answered first, as
            // a reader handling them itself would have.
            worker.wait().await;
        }
        self.trust.let_in.lock().unwrap().remove(&id);
        // Its way to its writer goes with it, so the writer can finish.
        self.conns.lock().unwrap().remove(&id);
        // Hanging up leaves every session it is in, closing all its
        // channels: out of the sessions first, so each terminal it watched
        // tells its watchers once (when the channel closes), not twice.
        self.sessions.lock().unwrap().leave_all(conn.id);
        // Nothing is held for it, however it ended (D26).
        conn.close_all();
        // Its subscription's sender holds a way to its writer: stopped first.
        let subscription = conn.subscription.lock().unwrap().take();
        if let Some(mut sending) = subscription {
            sending.stop().await;
        }
        self.events.unsubscribe(conn.id);
        let (hangup, queued) = tell_why_hung_up(&conn, hung_up).await;
        let asked = conn.handed_over.load(Ordering::SeqCst);
        // It holds a way to the writer too.
        drop(telling_release);
        drop(conn);
        // A handover in place counts only while it is still the one in
        // progress: once its exec failed and this daemon carried on (or a
        // later one began), its asker hanging up changes nothing, and the
        // log says so (a test waits for that rather than watching a while).
        let now = self.handover.in_place.lock().unwrap().as_ref().map(|p| p.round);
        let handed_over = ends_the_daemon(asked, now);
        if asked != ASKED_NOTHING && !handed_over {
            log!(self.config.log, "yori: the asker of a restart in place no longer under way hung up; carrying on");
        }
        let handed_on = if hung_up {
            // One that doesn't take what it is sent is cut off without it.
            let written = tokio::time::timeout(flush_wait(), &mut writer).await.is_ok();
            if !written {
                writer.abort();
            }
            queued && written
        } else {
            let _ = writer.await;
            true
        };
        let cut_off = served::cut_off(&self, hangup, network, handed_on);
        ended.0.send_replace(true);
        if handed_over {
            self.handover.handed_over.send_replace(true);
        }
        Served { ended: result, cut_off, reader: Some(rd) }
    }

    /// One message on `channel` that isn't a request on channel 0 (those
    /// go to the connection's worker): something for the terminal attached
    /// on that channel. The daemon decides it by the connection's grant:
    /// every refusal is an `Error` and changes nothing.
    async fn handle(&self, conn: &Conn, channel: u16, msg: ClientMsg) -> Result<()> {
        match (channel, msg.is_request()) {
            (0, _) => bail!("{} goes on a terminal's channel, not channel 0", msg.kind()),
            (_, true) => bail!("{} goes on channel 0, not a terminal's channel", msg.kind()),
            (_, false) => self.on_channel(conn, channel, msg).await,
        }
    }
}

/// How many messages may wait for a connection's writer: answers and every
/// channel's messages. A channel's own share is bounded by its credit.
const OUT_QUEUE: usize = 256;

/// How many requests may wait for a connection's worker; past that, its
/// reader waits too.
const REQUEST_QUEUE: usize = 64;

#[cfg(test)]
mod tests;
mod writing;
