//! Attaching to a terminal ([`Client::attach`]) and the attached
//! terminal itself ([`Attachment`]): its events, and the calls that act
//! on it.

use crate::v17::attachment::{Command, Fed, Open};

/// Owned future returned by [`Attachment::begin_mic_start`].
pub type MicStartFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<crate::mic::MicSession, Error>> + Send>>;
use crate::{Client, Error, Event, MemberId, Runtime, Size, TerminalId, v17};
use bytes::Bytes;
use std::sync::Arc;
use tokio::sync::mpsc;

impl Client {
    /// Attach to a terminal with a window of `size`: its size and a
    /// `Redraw` come first, then live output. The daemon decides who
    /// drives: the first member who may drive does, until someone takes.
    /// A terminal is attached at most once per client at a time.
    pub async fn attach(&self, terminal: &TerminalId, size: Size) -> Result<Attachment, Error> {
        self.attach_as(terminal, size, false).await
    }

    /// [`Client::attach`], with the terminal's history from before
    /// ([`Feature::History`](crate::Feature::History)): its newest lines of
    /// scrollback, up to 10,000 lines and 4 MiB (the oldest left out past
    /// either), come as [`Event::History`] between the size and the first
    /// `Redraw`, at the link's own pace. For a pane showing a terminal it
    /// hasn't shown before; attaching again after a reconnect never asks
    /// for it, since the screen keeps its own. The daemon sends it only
    /// where it would send the screen: what this connection may watch.
    pub async fn attach_with_history(&self, terminal: &TerminalId, size: Size) -> Result<Attachment, Error> {
        self.attach_as(terminal, size, true).await
    }

    async fn attach_as(&self, terminal: &TerminalId, size: Size, history: bool) -> Result<Attachment, Error> {
        let core = self.core.clone();
        let name = terminal.as_str().to_string();
        let opened = self.runtime.run(v17::attachment::open(core, name, size, history)).await??;
        Ok(Attachment {
            terminal: terminal.clone(),
            events: opened.events,
            commands: opened.commands,
            fed: opened.fed,
            open: opened.open,
            blind: self.core.blind(),
            core: self.core.clone(),
            _runtime: self.runtime.clone(),
        })
    }
}

/// One attached terminal: its events, and the calls that act on it. Calls
/// return at once; what the daemon refuses comes back as an
/// [`Event::Error`]. Dropping it detaches.
pub struct Attachment {
    terminal: TerminalId,
    events: mpsc::Receiver<Event>,
    commands: mpsc::Sender<Command>,
    fed: Arc<Fed>,
    /// Its channel while one is open, so dropping it marks the channel
    /// closing at once (attaching again then waits for it to close).
    open: Arc<Open>,
    /// Keys typed while its machine isn't answering.
    blind: v17::blind::Blind,
    core: Arc<v17::Core>,
    _runtime: Arc<Runtime>,
}

impl Attachment {
    /// How many calls may wait to be sent to the daemon; one more is
    /// refused with [`Error::Busy`].
    pub const QUEUE: usize = 1024;

    /// The terminal it is attached to.
    pub fn terminal(&self) -> &TerminalId {
        &self.terminal
    }

    /// The next event; `None` once nothing more comes (it was detached, or
    /// after `Exited`, `Lost`, `Detached` or a final `Error`).
    pub async fn next(&mut self) -> Option<Event> {
        self.events.recv().await
    }

    /// The next event if one is waiting.
    pub fn try_next(&mut self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    /// Keys for the program, as the terminal sends them. Reach it while
    /// this client's person drives (D26: every window of theirs types), or
    /// while nobody does and they may drive (the first key takes it, and is
    /// sent); otherwise the daemon drops them.
    /// While another machine isn't answering ([`MachineState::NotAnswering`](crate::MachineState::NotAnswering))
    /// at most 64 KiB of keys are passed on from when it stopped, going on
    /// the same connection in order if it heals; more are refused,
    /// [`Error::KeysNotSent`] (the pane says "not connected: keys not
    /// sent"). Keys typed for a connection that ended are never sent on the
    /// next one.
    pub fn input(&self, bytes: impl Into<Bytes>) -> Result<(), Error> {
        let bytes = bytes.into();
        let len = bytes.len();
        self.blind.take(len)?;
        // Counted only if it goes: refused here, it is given back.
        self.send(Command::Input(bytes)).inspect_err(|_| self.blind.give_back(len))
    }

    /// As [`Attachment::input`], but waiting for room when too much is
    /// queued for the daemon instead of refusing it ([`Error::Busy`]): the
    /// caller is held up, so keys read from a stream (`yori attach`'s
    /// stdin) back up there and none is lost, however slow the link. Keys typed
    /// blind are bounded as for `input` ([`Error::KeysNotSent`]);
    /// `Error::Closed` once the attachment has ended. While the connection is
    /// being made again, keys are taken and go nowhere, as `input`'s do.
    pub async fn input_wait(&self, bytes: impl Into<Bytes>) -> Result<(), Error> {
        let bytes = bytes.into();
        let len = bytes.len();
        self.blind.take(len)?;
        // A tokio channel needs no runtime of the caller's to wait on.
        self.commands.send(Command::Input(bytes)).await.map_err(|_| {
            self.blind.give_back(len);
            Error::Closed
        })
    }

    /// This window's size now. Reaches the terminal while this connection
    /// leads it: it drives, and typed last, or this size comes while it
    /// looks at the terminal ([`Attachment::look`]; D26).
    pub fn resize(&self, size: Size) -> Result<(), Error> {
        self.send(Command::Resize(size))
    }

    /// Take control of this terminal: an Owner gets it at once, an Editor
    /// asks its driver ([`Event::ControlRequested`]).
    pub fn take(&self) -> Result<(), Error> {
        self.send(Command::Take)
    }

    /// Ask the driver for control, never taking it (the
    /// `drive.ask` action): as [`Attachment::take`] for an Editor, and for an
    /// Owner who would rather ask. Where the daemon lacks
    /// [`Feature::Asks`](crate::Feature::Asks), as [`Attachment::take`].
    pub fn ask_to_drive(&self) -> Result<(), Error> {
        self.send(Command::AskOnly)
    }

    /// Take back this client's ask to drive: it ends,
    /// [`AskEnd::Cancelled`](crate::AskEnd::Cancelled). Needs [`Feature::Asks`](crate::Feature::Asks).
    pub fn cancel_ask(&self) -> Result<(), Error> {
        self.send(Command::CancelAsk)
    }

    /// The driver turns `member`'s ask down: "Not now".
    /// Their ask ends, and they may not ask again for a while. Needs
    /// [`Feature::Asks`](crate::Feature::Asks).
    pub fn not_now(&self, member: MemberId) -> Result<(), Error> {
        self.send(Command::NotNow(member))
    }

    /// Hand this terminal back: its daemon
    /// gives it to whoever drove before this client's person did, if they
    /// still watch and may drive, else nobody drives; every watcher is
    /// told which ([`Event::ControlMoved`]). A daemon without
    /// [`Feature::ControlNews`](crate::Feature::ControlNews) is asked to stop driving instead: nobody
    /// drives then.
    pub fn hand_back(&self) -> Result<(), Error> {
        self.send(Command::HandBack)
    }

    /// Hand this terminal to `member`, who watches it and may drive: its
    /// driver or an Owner may.
    pub fn give(&self, member: MemberId) -> Result<(), Error> {
        self.send(Command::Give(member))
    }

    /// Whether this client's person looks at this terminal now: the focused
    /// pane of the tab shown in a window that isn't minimised. Said to the
    /// daemon only once it has stayed 150 ms, and again by itself after
    /// reconnecting; the terminal's watchers hear it ([`Event::Looking`]). A
    /// report that decides nothing; nothing is said until the first call (not
    /// looking).
    pub fn look(&self, looking: bool) -> Result<(), Error> {
        self.send(Command::Look(looking))
    }

    /// This client's person has **seen** this terminal's agent up to
    /// `turn`: its tab was viewed (selected, in a window that
    /// has the system's focus), or a `yori attach` window had the focus,
    /// once that many of its turns had ended. Its daemon keeps the highest
    /// it is told for this person, and tells only them
    /// ([`Agent::seen`](crate::Agent::seen)); a lower or equal turn changes nothing, so saying
    /// it again is harmless. Nothing is sent to a daemon without
    /// [`Feature::Seen`](crate::Feature::Seen).
    pub fn seen(&self, turn: u64) -> Result<(), Error> {
        self.send(Command::Seen(turn))
    }

    /// The pane has fed this many bytes of `Redraw` and `Output` to its
    /// screen, in the order they came: credit for more. A
    /// terminal's channel is sent at most 1 MiB that hasn't been fed; one
    /// that falls behind is sent the latest redraw once it has caught up.
    pub fn fed(&self, bytes: usize) {
        self.fed.add(bytes);
    }

    /// Start passing microphone audio into this attached terminal (M10i).
    ///
    /// Authorizes the stream on the terminal's channel and binds it to the
    /// machine's warm `yori-mic/1` QUIC transport (or local channel).
    pub async fn mic_start(&self) -> Result<crate::mic::MicSession, Error> {
        self.begin_mic_start()?.await
    }

    /// Non-blocking start for callers running a `select!` loop on this
    /// attachment: enqueues `Command::MicStart` immediately and returns an owned
    /// future that completes once the daemon authorizes and binds `yori-mic/1`.
    pub fn begin_mic_start(&self) -> Result<MicStartFuture, Error> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.send(Command::MicStart(tx))?;
        let core = self.core.clone();
        let commands = self.commands.clone();
        let runtime = self._runtime.clone();
        Ok(Box::pin(async move {
            runtime
                .run(async move {
                    let started = rx.await.map_err(|_| Error::Closed)??;
                    match core.attach_mic_transport(&started, commands.clone()).await {
                        Ok(transport) => Ok(crate::mic::MicSession::new(started, transport)),
                        Err(err) => {
                            let _ = commands.try_send(Command::MicStop);
                            Err(err)
                        }
                    }
                })
                .await?
        }))
    }

    /// Stop passing microphone audio on this attached terminal.
    pub fn mic_stop(&self) -> Result<(), Error> {
        self.send(Command::MicStop)
    }

    /// Leave the terminal; it keeps running. Dropping the attachment
    /// does the same.
    pub fn detach(self) {}

    /// Leave the terminal and wait until the daemon has closed its channel
    /// (at most 2 s; at once while there is no connection, or once the
    /// terminal has ended or its channel was closed anyway): for a process
    /// about to exit (`yori attach`'s `^] d`), whose detach would otherwise
    /// be a connection dropped. Keys queued before it go first; with too
    /// much queued it waits for room, so the `Close` is always sent.
    pub async fn close(self) {
        let (done, closed) = tokio::sync::oneshot::channel();
        let runtime = self._runtime.clone();
        // Kept, its events with it, until the close is done: an attachment
        // whose events have gone would be closed without waiting, its task
        // taking that for the app going away. Waited for on the client's
        // runtime (the caller's needs none), at most twice the task's own
        // wait, as a backstop.
        let commands = self.commands.clone();
        let waited = runtime
            .run(tokio::time::timeout(v17::attachment::CLOSED_WAIT * 2, async move {
                if commands.send(Command::Close(done)).await.is_ok() {
                    let _ = closed.await;
                }
            }))
            .await;
        let _ = waited;
        drop(self);
    }

    /// Queue `command` for the daemon, never waiting: refused when the
    /// queue is full, or once the attachment has ended.
    fn send(&self, command: Command) -> Result<(), Error> {
        self.commands.try_send(command).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => Error::Busy,
            mpsc::error::TrySendError::Closed(_) => Error::Closed,
        })
    }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        // Its task closes the channel once it sees the attachment gone;
        // until then the channel is already closing, so attaching the
        // terminal again at once waits for it rather than being refused.
        self.open.closing();
    }
}
