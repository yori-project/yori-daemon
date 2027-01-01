//! One connection's life once it has said hello: its reader, its worker and
//! its writer, what each message on a channel is, and what ends the daemon
//! as it closes.

use crate::conn::{Conn, LookingGate, TrustedConn};
use crate::grant::{Grant, MadeFrom, Peer};
use crate::hang_up::tell_why_hung_up;
use crate::log::log;
use crate::served::{self, Hangup, Served};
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

/// A connection that said hello and was let in: its id here, the name its hello
/// says its person goes by and the capabilities it listed, what its
/// transport granted it and proved it is, the path it came by (none on
/// this machine's own socket), and where it was made from.
pub(crate) struct Greeted {
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) capabilities: Vec<String>,
    pub(crate) grant: Grant,
    pub(crate) peer: Peer,
    pub(crate) path: Option<yori_net::quic::Path>,
    pub(crate) caller: MadeFrom,
}

/// A connection's two ends, read and written in the major it speaks.
pub(crate) struct Wire<R, W> {
    pub(crate) rd: proto::Reader<R>,
    pub(crate) wr: proto::Writer<W>,
    pub(crate) speech: Speech,
}

/// A connection's reading: its messages from `rd`, in the major `speech`
/// says, until it is hung up on (`hangup`).
struct Reading<'a, R> {
    rd: &'a mut proto::Reader<R>,
    speech: Speech,
    hangup: &'a mut watch::Receiver<Option<Hangup>>,
}

/// What a connection's reader passes on: requests to its worker, and
/// answers made in its major's own words to its writer.
struct Passing {
    requests: mpsc::Sender<ClientMsg>,
    answers: mpsc::Sender<Bytes>,
}

/// How a connection's reading ended.
enum Read {
    /// The daemon hung up on it.
    HungUp,
    /// It closed, or broke, or its worker is gone.
    Ended(Result<()>),
}

impl Read {
    /// How the connection's serving ended: well, when the daemon hung up.
    fn ended(self) -> Result<()> {
        match self {
            Read::HungUp => Ok(()),
            Read::Ended(result) => result,
        }
    }
}

impl Daemon {
    /// Serve `greeted` once it has said hello, over `wire`: legacy and
    /// major 1 alike, but for how each message is read and said.
    /// `registering`: it was let in by the trust store, which may not
    /// change until it is registered for changes (this holds the lock that
    /// keeps it so).
    pub(crate) async fn serve_as<R, W>(
        self: Arc<Self>,
        wire: Wire<R, W>,
        greeted: Greeted,
        registering: Option<tokio::sync::MutexGuard<'_, ()>>,
    ) -> Served<R>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let Wire { mut rd, mut wr, speech } = wire;
        let (id, path) = (greeted.id, greeted.path.clone());
        let network = path.is_some();
        let welcome = Welcome { client_id: id, role: greeted.grant.most(), capabilities: speech.capabilities() };
        let (conn, out_rx, mut hangup) = self.register(greeted);
        // Let in by the trust store: changes to it reach this connection,
        // from before it is welcomed (what they send waits in its queue).
        let ended = watch::channel(false);
        if registering.is_some() {
            self.let_in_by_trust(&conn, path, ended.1.clone());
        }
        drop(registering);
        self.stops.before_welcome().await;
        let greeting = speech.welcome(welcome, self.build_said());
        if let Err(e) = welcomed(&mut wr, greeting, &mut hangup).await {
            self.unregister(id);
            let cut_off = served::cut_off(&self, conn.hangup.borrow().clone(), network, false);
            ended.0.send_replace(true);
            return Served { ended: Err(e), cut_off, reader: Some(rd) };
        }

        // What the reader answers at once in major 1's own words (a request
        // it doesn't know) goes to the writer beside the queue.
        let (answers, answers_rx) = mpsc::channel::<Bytes>(OUT_QUEUE);
        let queues = Queues { out: out_rx, answers: answers_rx, flushes: conn.flushes.clone() };
        let writer = tokio::spawn(write_out(wr, queues, speech, (self.config.log.clone(), id)));
        // An owner is told what owners are told (the files not read, when
        // its client asked, then the latest release) before anything it
        // asks is answered, and as it changes.
        let telling_release = self.tell_what_owners_are_told(&conn).await;
        let (requests, mut worker) = self.request_worker(&conn);
        let reading = Reading { rd: &mut rd, speech, hangup: &mut hangup };
        let read = self.read_all(&conn, reading, Passing { requests, answers }).await;
        let hung_up = matches!(read, Read::HungUp);
        self.finish_requests(&conn, &mut worker, hung_up).await;
        self.app_bridge.unregister(conn.id);
        self.browsers.unregister(conn.id);
        self.leave(&conn).await;
        let (hangup, queued) = tell_why_hung_up(&conn, hung_up).await;
        let asked = conn.handed_over.load(Ordering::SeqCst);
        // It holds a way to the writer too.
        drop(telling_release);
        drop(conn);
        let handed_over = self.ends_this_daemon(asked);
        let handed_on = finished(writer, hung_up, queued).await;
        let cut_off = served::cut_off(&self, hangup, network, handed_on);
        ended.0.send_replace(true);
        if handed_over {
            self.handover.handed_over.send_replace(true);
        }
        Served { ended: read.ended(), cut_off, reader: Some(rd) }
    }

    /// `greeted`'s connection, registered, with what its writer sends and
    /// its hangup, watched from now.
    fn register(&self, greeted: Greeted) -> (Conn, mpsc::Receiver<(u16, ServerMsg)>, watch::Receiver<Option<Hangup>>) {
        let Greeted { id, name, capabilities, grant, peer, caller, .. } = greeted;
        // Everything this connection sends goes through one queue, so the
        // channels' forwarders and the answers to requests never interleave
        // frames. Each channel's output is bounded by its credit.
        let (out, out_rx) = mpsc::channel::<(u16, ServerMsg)>(OUT_QUEUE);
        // Its hangup is watched from now, before it is registered, so a
        // removal made at any moment after (while `Welcome` is written, say)
        // is seen.
        let (hangup, hangup_rx) = watch::channel(None);
        let conn = Conn {
            id,
            checked_paste: Arc::default(),
            changing_keys: self.trust.changing_keys.clone(),
            name,
            capabilities: capabilities.into(),
            grant,
            peer,
            out,
            channels: Arc::new(Mutex::new(BTreeMap::new())),
            handed_over: Arc::new(AtomicU64::new(ASKED_NOTHING)),
            subscription: Arc::new(Mutex::new(None)),
            hangup: Arc::new(hangup),
            flushes: Flushes::default(),
            looking: Arc::new(Mutex::new(LookingGate::default())),
            caller,
        };
        self.conns.lock().unwrap().insert(id, conn.clone());
        (conn, out_rx, hangup_rx)
    }

    /// `conn`'s requests, finished: stopped when the daemon hung up on it
    /// (`hung_up`), else the ones it sent before hanging up answered first,
    /// as a reader handling them itself would have.
    async fn finish_requests(&self, conn: &Conn, worker: &mut TaskGuard, hung_up: bool) {
        conn.checked_paste.close();
        match hung_up {
            true => self.stop_hung_up(conn, worker).await,
            false => worker.wait().await,
        }
    }

    /// `conn`, let in by the trust store and served until `ended`:
    /// registered for the store's changes, from before it is welcomed
    /// (what they send waits in its queue). Only a key is let in so.
    fn let_in_by_trust(&self, conn: &Conn, path: Option<yori_net::quic::Path>, ended: watch::Receiver<bool>) {
        let Peer::Key { key, .. } = conn.peer else { return };
        let trusted = TrustedConn { key, conn: conn.clone(), ended, path };
        self.trust.let_in.lock().unwrap().insert(conn.id, trusted);
    }

    /// Connection `id`, out of the trust store's registrations and the
    /// connections: its way to its writer goes with it, so the writer can
    /// finish.
    fn unregister(&self, id: u64) {
        self.trust.let_in.lock().unwrap().remove(&id);
        self.conns.lock().unwrap().remove(&id);
    }

    /// Requests run one at a time, in the order they came, on a task of
    /// their own, so a slow one (starting a holder, a handover, `Status`)
    /// never holds up the input, credit and control of any channel, which
    /// the reader handles as they come: the worker, and the way to it.
    fn request_worker(self: &Arc<Self>, conn: &Conn) -> (mpsc::Sender<ClientMsg>, TaskGuard) {
        let (requests, mut queue) = mpsc::channel::<ClientMsg>(REQUEST_QUEUE);
        let (daemon, conn) = (self.clone(), conn.clone());
        let worker = TaskGuard::spawn(async move {
            while let Some(msg) = queue.recv().await {
                let id = msg.id();
                if let Err(e) = daemon.request(&conn, msg).await {
                    let _ = conn.out.send((0, conn.refused(id, &e))).await;
                }
            }
        });
        (requests, worker)
    }

    /// Read `conn`'s messages until it ends or is hung up on, passing each
    /// on. What it passes on through goes with it.
    async fn read_all<R: AsyncRead + Unpin>(&self, conn: &Conn, reading: Reading<'_, R>, passing: Passing) -> Read {
        let Reading { rd, speech, hangup } = reading;
        // Removed before reading began: never served.
        if hangup.borrow_and_update().is_some() {
            return Read::HungUp;
        }
        loop {
            // The framed reader is cancel-safe: a hangup loses no message.
            let got = tokio::select! {
                biased;
                _ = hangup.changed() => return Read::HungUp,
                got = proto::recv_frame(rd) => got,
            };
            if let Some(ended) =
                self.take(conn, got.and_then(|f| f.map(|f| speech.heard(&f)).transpose()), &passing).await
            {
                return Read::Ended(ended);
            }
        }
    }

    /// What `conn` sent, as its major heard it, passed on: what its major
    /// can't read, or answers at once, is answered. The reading's end, if
    /// this ends it.
    async fn take(&self, conn: &Conn, heard: Result<Option<Heard>>, passing: &Passing) -> Option<Result<()>> {
        let (channel, msg) = match heard {
            Ok(Some(Heard::Message(channel, msg))) => (channel, msg),
            Ok(Some(Heard::Answered(frame))) => {
                let _ = passing.answers.send(frame).await;
                return None;
            }
            Ok(Some(Heard::Unreadable(channel, note) | Heard::Refused(channel, note))) => {
                let _ = conn.out.send((channel, *note)).await;
                return None;
            }
            Ok(None) => return Some(Ok(())),
            Err(e) => return Some(Err(e)),
        };
        match (channel, msg) {
            (0, msg) if msg.is_request() => passing.requests.send(msg).await.is_err().then_some(Ok(())),
            // Which client it is (version 13 to 17's driving coming back,
            // gone with D26): taken and passed over, answering nothing, so
            // a client that still says it is served as ever.
            (0, ClientMsg::Instance { .. }) => None,
            (channel, msg) => {
                let id = msg.id();
                if let Err(e) = self.handle(conn, channel, msg).await {
                    let _ = conn.out.send((channel, conn.refused(id, &e))).await;
                }
                None
            }
        }
    }

    /// `conn` is no longer served: out of the trust store's registrations,
    /// the connections and every session it is in, every channel closed,
    /// its subscription stopped.
    async fn leave(&self, conn: &Conn) {
        self.unregister(conn.id);
        self.app_actions.forget(conn.id);
        self.setup.forget(conn.id);
        self.sandbox.forget(conn.id);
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
    }

    /// Whether a connection that asked for `asked` ends this daemon as it
    /// closes. A handover in place counts only while it is still the one
    /// in progress: once its exec failed and this daemon carried on (or a
    /// later one began), its asker hanging up changes nothing, and the log
    /// says so (a test waits for that rather than watching a while).
    fn ends_this_daemon(&self, asked: u64) -> bool {
        let now = self.handover.in_place.lock().unwrap().as_ref().map(|p| p.round);
        let handed_over = ends_the_daemon(asked, now);
        if asked != ASKED_NOTHING && !handed_over {
            log!(self.config.log, "yori: the asker of a restart in place no longer under way hung up; carrying on");
        }
        handed_over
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

/// Send `greeting` on `wr`. A peer that doesn't read can hold it up: hung
/// up on meanwhile (`hangup`), it has [`flush_wait`] more to take it, as
/// anything it is owed, and is ended there if it doesn't. Welcomed, it is
/// ended as any connection is, told why (#231).
async fn welcomed<W: AsyncWrite + Unpin>(
    wr: &mut proto::Writer<W>,
    greeting: Result<Bytes>,
    hangup: &mut watch::Receiver<Option<Hangup>>,
) -> Result<()> {
    let hung_up_and_waited = async {
        let _ = hangup.wait_for(Option::is_some).await;
        tokio::time::sleep(flush_wait()).await;
    };
    tokio::select! {
        biased;
        sent = async { proto::send_frame(wr, greeting?).await } => sent,
        _ = hung_up_and_waited => Err(anyhow::anyhow!("closed before it was welcomed: it was hung up on")),
    }
}

/// Whether a connection's `writer` handed on everything it was owed: one
/// hung up on that doesn't take what it is sent is cut off without it
/// (`queued`: all of it was queued).
async fn finished(mut writer: tokio::task::JoinHandle<()>, hung_up: bool, queued: bool) -> bool {
    if !hung_up {
        let _ = writer.await;
        return true;
    }
    let written = tokio::time::timeout(flush_wait(), &mut writer).await.is_ok();
    if !written {
        writer.abort();
    }
    queued && written
}

/// How many messages may wait for a connection's writer: answers and every
/// channel's messages. A channel's own share is bounded by its credit.
const OUT_QUEUE: usize = 256;

/// How many requests may wait for a connection's worker; past that, its
/// reader waits too.
const REQUEST_QUEUE: usize = 64;

#[cfg(test)]
mod agent_handover_tests;
#[cfg(test)]
mod tests;
mod writing;
