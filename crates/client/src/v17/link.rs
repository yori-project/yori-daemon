//! One connection to the daemon, said hello on ([`Link`]): what it sends
//! and what waits on it, the requests waiting for their answers and the
//! channels open on it, and the task that writes its frames.

use super::speech::Speech;
use super::{Wr, chat, exec, files, sharing, worktrees};
use crate::Error;
use bytes::Bytes;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use yori_proto::{self as proto, ClientMsg, ServerMsg};

/// How long attaching waits for the same terminal's earlier channel to
/// close on this connection (a terminal is attached once per connection).
const CLOSE_WAIT: Duration = Duration::from_secs(5);

/// What one request is waiting for.
pub(super) enum Waiter {
    /// Its answer, whatever it is, or why none could be read.
    Answer(oneshot::Sender<Result<ServerMsg, Error>>),
    /// An `Attach` (`history`: `AttachWithHistory`): the channel it opens,
    /// or why not.
    Attach { key: String, history: bool, reply: oneshot::Sender<Result<Opening, Error>> },
    /// An `Invite`: the channel it opens, or why not.
    Invite { reply: oneshot::Sender<Result<sharing::InviteOpening, Error>> },
    /// A `PairOpen` or `PairDial`: the pairing's channel, or why not. A
    /// `WatchNearby` too: its watch's channel.
    Pairing { reply: oneshot::Sender<Result<Opened, Error>> },
    /// A `ReadFile`: the read's channel, or why not.
    Read { reply: oneshot::Sender<Result<files::ReadOpening, Error>> },
    /// A `WriteFile`: the write's channel, or why not.
    Write { reply: oneshot::Sender<Result<files::WriteOpening, Error>> },
    /// An `Exec`: its channel, or why not.
    Exec { reply: oneshot::Sender<Result<exec::ExecOpening, Error>> },
    /// A `Worktrees`: its list, and the same list once more when the
    /// first lacks a size.
    Worktrees(worktrees::Waiting),
    /// A `ChatWatch`: the watch's channel, or why not.
    Chat { reply: chat::OpeningReply },
}

impl Waiter {
    /// Its request got nothing this client could read: `error`, never the
    /// daemon's own refusal, to whoever waits.
    pub(super) fn fail(self, error: Error) {
        match self {
            Waiter::Answer(reply) => drop(reply.send(Err(error))),
            Waiter::Worktrees(waiting) => waiting.failed(error),
            Waiter::Chat { reply } => drop(reply.send(Err(chat::NotOpened::Failed(error)))),
            Waiter::Pairing { reply } => drop(reply.send(Err(error))),
            Waiter::Attach { reply, .. } => drop(reply.send(Err(error))),
            Waiter::Invite { reply } => drop(reply.send(Err(error))),
            Waiter::Read { reply } => drop(reply.send(Err(error))),
            Waiter::Write { reply } => drop(reply.send(Err(error))),
            Waiter::Exec { reply } => drop(reply.send(Err(error))),
        }
    }
}

/// A pairing's channel, just opened: its number, and what comes on it.
pub(crate) struct Opened {
    pub channel: u16,
    pub inbox: mpsc::UnboundedReceiver<ServerMsg>,
    /// A pairing window for anywhere: the `y1:` address it is reached at.
    pub anywhere: Option<String>,
    /// A window: when it closes by itself, by the daemon's own time left
    /// as it opened it. `None` for a dial.
    pub ends: Option<std::time::Instant>,
}

/// A terminal's channel, just opened: what `Attached` said, and where
/// the reader sends what comes on it from now on.
pub(crate) struct Opening {
    pub channel: u16,
    /// History comes before the redraw (`AttachWithHistory` was sent).
    pub history: bool,
    /// The terminal's address, as the daemon named it.
    pub terminal: String,
    /// The terminal's id, from a daemon of 22 or later: what attaching again
    /// asks for.
    pub terminal_id: Option<u64>,
    pub cols: u16,
    pub rows: u16,
    pub screen: Bytes,
    pub inbox: mpsc::UnboundedReceiver<ServerMsg>,
}

/// An open channel, for the reader.
pub(super) struct Route {
    /// What it was attached as.
    pub(super) key: String,
    pub(super) tx: mpsc::UnboundedSender<ServerMsg>,
}

/// One connection to the daemon, said hello on.
pub(crate) struct Link {
    /// This connection's member id.
    pub me: u64,
    /// Its grant shows it every session (an Owner of the machine), as its
    /// transport says: never from `Welcome.role`, which is only the most
    /// the grant gives anywhere (an Owner of one session says Owner too).
    pub(super) sees_all: bool,
    pub(super) capabilities: Vec<String>,
    /// The daemon's build, as its welcome said it (in legacy, none), or
    /// its status, asked once ([`super::said`]).
    pub(super) build: Mutex<Option<yori_proto::Build>>,
    /// The files the daemon didn't read, as it said them on this
    /// connection. Each is published only while this is the client's
    /// connection.
    pub(super) files_not_read: Mutex<Option<yori_proto::FilesNotRead>>,
    /// The forwards the daemon holds, as it told them on this connection:
    /// published, as the files are, only while this is the client's.
    pub(super) forwards: Mutex<Option<Vec<crate::forwards::Forward>>>,
    /// How its frames are said and read.
    pub(super) speech: Speech,
    pub(super) out: mpsc::Sender<Bytes>,
    /// High-priority outbound frames (interactive terminal input and resize)
    /// written ahead of bulk traffic such as `Credit`, file uploads, and
    /// channel-0 requests.
    pub(super) urgent: mpsc::Sender<Bytes>,
    pub(super) waiting: Mutex<HashMap<u64, Waiter>>,
    pub(super) routes: Mutex<HashMap<u16, Route>>,
    /// Terminals whose channel was closed here and isn't `Closed` yet.
    pub(super) closing: Mutex<HashMap<String, watch::Sender<bool>>>,
    /// Set once the connection has ended.
    pub(super) gone: watch::Sender<bool>,
    /// The QUIC connection it is on, to another machine: open as long as
    /// this is.
    pub(super) _quic: Option<yori_net::quic::Connection>,
    /// Why the machine said it lets this home in no more, as the last
    /// message on the connection (`LetInNoMore`, #231): acted on once it
    /// ends, before anything its closing packet says.
    pub(super) cut_off: Mutex<Option<String>>,
}

impl Link {
    /// Send `msg` on `channel`, as the connection speaks.
    /// `Disconnected` once the connection has ended.
    pub async fn send(&self, channel: u16, msg: &ClientMsg) -> Result<(), Error> {
        let frame = self.speech.frame(channel, msg)?;
        self.out.send(frame).await.map_err(|_| Error::Disconnected)
    }

    /// Send an interactive frame (`Input` or `Resize`) on `channel` ahead of
    /// queued normal/bulk frames. `Disconnected` once the connection has ended.
    pub async fn send_urgent(&self, channel: u16, msg: &ClientMsg) -> Result<(), Error> {
        let frame = self.speech.frame(channel, msg)?;
        self.urgent.send(frame).await.map_err(|_| Error::Disconnected)
    }

    /// Queue `msg` on `channel`, as the connection speaks, without
    /// waiting: `Busy` if too much is waiting, `Disconnected` once the
    /// connection has ended.
    pub fn send_now(&self, channel: u16, msg: &ClientMsg) -> Result<(), Error> {
        self.out_now(self.speech.frame(channel, msg)?)
    }

    /// Queue `frame` for the daemon without waiting: `Busy` if too much is
    /// waiting, `Disconnected` once the connection has ended.
    pub fn out_now(&self, frame: Bytes) -> Result<(), Error> {
        self.out.try_send(frame).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => Error::Busy,
            mpsc::error::TrySendError::Closed(_) => Error::Disconnected,
        })
    }

    /// Send `Close` on `channel` without waiting, from where nothing can
    /// wait (a drop): at once if there is room, else as soon as there is,
    /// after what is already queued. Never dropped while the connection
    /// lasts, so the daemon always ends what the channel runs.
    pub fn close_soon(&self, channel: u16) {
        let Ok(frame) = self.speech.frame(channel, &ClientMsg::Close) else { return };
        match self.out.try_send(frame) {
            Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => {}
            Err(mpsc::error::TrySendError::Full(frame)) => {
                // Too much is waiting: queued by a task of its own, which
                // ends once it is (or the connection has ended).
                if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                    let out = self.out.clone();
                    runtime.spawn(async move {
                        let _ = out.send(frame).await;
                    });
                }
            }
        }
    }

    /// Close `channel` (attached as `key`): its `Closed` comes later.
    pub async fn close(&self, channel: u16, key: &str) {
        self.mark_closing(key);
        if self.send(channel, &ClientMsg::Close).await.is_err() {
            self.closed(key);
        }
    }

    /// `key`'s channel here is about to be closed: attaching it again
    /// waits for its `Closed` from now on.
    pub fn mark_closing(&self, key: &str) {
        self.closing.lock().unwrap().entry(key.to_string()).or_insert_with(|| watch::channel(false).0);
    }

    pub fn closed(&self, key: &str) {
        if let Some(done) = self.closing.lock().unwrap().remove(key) {
            let _ = done.send(true);
        }
    }

    /// Wait until `key`'s earlier channel here has closed, if one is closing.
    pub(super) async fn until_closed(&self, key: &str) {
        let Some(mut done) = self.closing.lock().unwrap().get(key).map(|d| d.subscribe()) else { return };
        let _ = tokio::time::timeout(CLOSE_WAIT, done.wait_for(|d| *d)).await;
    }

    /// Send a request on channel 0 and wait for its answer.
    pub(super) async fn ask(&self, id: u64, msg: ClientMsg) -> Result<ServerMsg, Error> {
        let (reply, answer) = oneshot::channel();
        self.waiting.lock().unwrap().insert(id, Waiter::Answer(reply));
        if let Err(e) = self.send(0, &msg).await {
            self.waiting.lock().unwrap().remove(&id);
            return Err(e);
        }
        match answer.await {
            Ok(Ok(ServerMsg::Error { message, .. })) => Err(Error::Refused(message)),
            Ok(answer) => answer,
            Err(_) => Err(Error::Disconnected),
        }
    }

    /// The connection has ended: every request still waiting is answered
    /// `Disconnected` (its waiter dropped), every attachment's channel ends.
    pub(super) fn end(&self) {
        let _ = self.gone.send(true);
        self.waiting.lock().unwrap().clear();
        self.routes.lock().unwrap().clear();
        for (_, done) in self.closing.lock().unwrap().drain() {
            let _ = done.send(true);
        }
    }

    pub(super) fn is_gone(&self) -> bool {
        *self.gone.borrow()
    }
}

/// Write `urgent` and `frames` to the daemon until the connection ends,
/// always draining `urgent` frames (interactive input and resize) ahead of
/// normal traffic.
pub(super) async fn write(
    mut wr: proto::Writer<Wr>,
    mut frames: mpsc::Receiver<Bytes>,
    mut urgent: mpsc::Receiver<Bytes>,
    link: Arc<Link>,
) {
    let mut gone = link.gone.subscribe();
    loop {
        let frame = tokio::select! {
            biased;
            _ = gone.wait_for(|g| *g) => None,
            Some(frame) = urgent.recv() => Some(frame),
            frame = frames.recv() => frame,
        };
        let Some(frame) = frame else { break };
        // The daemon stopped reading (it closes the connection): writing
        // ends here, and the reader reads what it still sends to its end,
        // its last message among it (`LetInNoMore`, #231), before the link
        // ends. What is asked from now is told it isn't sent. One that
        // stopped reading and keeps the connection open has the link end
        // all the same, `close_reason_wait` on, so the client dials again.
        if proto::send_frame(&mut wr, frame).await.is_err() {
            let _ = tokio::time::timeout(proto::timers::get().close_reason_wait, gone.wait_for(|g| *g)).await;
            break;
        }
    }
    link.end();
}

#[cfg(test)]
mod tests;
