//! The attachment's task: it carries the app's calls to the channel and
//! the channel's events to the app, until it ends.

mod calls;
mod reconnect;

use super::channel::{Channel, close, grant, send_keys};
use super::credit::{Fed, Owed};
use super::mapper::{After, Attaching, Mapper};
use super::pending::Pending;
use super::{Command, EVENTS, Keys, Open, Opened, again_as, queue};
use crate::v17::Core;
use crate::v17::link::{Link, Opening};
use crate::v17::sessions::find;
use crate::{Error, Event, MachineState, Size};
use std::sync::Arc;
use tokio::sync::{mpsc, watch};
use yori_proto::{ClientMsg, ServerMsg};

/// Attach `terminal` at `size`, and run the attachment until it is
/// detached, the terminal ends, or the client goes.
/// With `history`, its history first, if the daemon has it.
pub(crate) async fn open(core: Arc<Core>, terminal: String, size: Size, history: bool) -> Result<Opened, Error> {
    let link = core.current()?;
    let opening = core.attach(&link, &terminal, size, history).await?;
    let (events_tx, events) = mpsc::channel(EVENTS);
    // Bounded: a call finding it full is refused (`Error::Busy`), never
    // queued without limit. A person's typing and pasting stay far below it.
    let (commands, commands_rx) = mpsc::channel(crate::Attachment::QUEUE);
    let fed = Arc::new(Fed::default());
    let open = Arc::new(Open::default());
    let mut running = Running {
        state: core.state(),
        core,
        terminal,
        size,
        looking: false,
        told_looking: false,
        settles: None,
        mapper: Mapper::default(),
        pending: Pending::default(),
        owed: Owed::default(),
        commands: commands_rx,
        events: events_tx,
        fed: fed.clone(),
        open: open.clone(),
        pending_mic_start: None,
    };
    let (channel, now) = running.opened(&link, opening);
    grant(&channel, now).await;
    tokio::spawn(running.run(channel));
    Ok(Opened { events, commands, fed, open })
}

struct Running {
    core: Arc<Core>,
    /// The terminal, to attach it again: as it was asked for, then by its
    /// id once the list names the terminal attached, so attaching again
    /// after a restart never reaches another that took its name.
    terminal: String,
    /// The size the app last asked for: what attaching again asks.
    size: Size,
    /// Whether the app last said its person looks at it,
    /// and whether the channel open now was told they do: the daemon
    /// forgets it with the channel, so a new one is told again.
    looking: bool,
    told_looking: bool,
    /// When a change of `looking` has stayed [`LOOK_SETTLES`](super::LOOK_SETTLES), to say it.
    settles: Option<tokio::time::Instant>,
    mapper: Mapper,
    pending: Pending,
    owed: Owed,
    commands: mpsc::Receiver<Command>,
    events: mpsc::Sender<Event>,
    fed: Arc<Fed>,
    open: Arc<Open>,
    /// How the machine is doing: keys typed while it isn't answering are
    /// kept here, merged, until it is heard again.
    state: watch::Receiver<MachineState>,
    /// In-flight `MicStart` request awaiting `MicStarted` or `Error` on this channel.
    pending_mic_start: Option<(u64, tokio::sync::oneshot::Sender<Result<yori_proto::mic::MicStarted, Error>>)>,
}

/// Wait until `at`, if there is one (never otherwise).
async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// How a connected stretch ended.
enum Ended {
    /// Detached, the terminal ended, or the app is gone: stop.
    Done,
    /// The connection ended: attach again on the next.
    Lost,
}

impl Running {
    /// The channel `opening` opened on `link`, with its size and redraw
    /// queued for the app; and the credit to grant at once (none, unless
    /// the redraw is empty: it is fed like output).
    fn opened(&mut self, link: &Arc<Link>, opening: Opening) -> (Channel, u64) {
        let Opening { channel, history, terminal, terminal_id, cols, rows, screen, inbox } = opening;
        let key = std::mem::take(&mut self.terminal);
        self.terminal = again_as(&key, terminal_id, || {
            find(&self.core.subscribe().borrow(), &terminal)
                .filter(|t| matches!(t.state, crate::TerminalState::Running | crate::TerminalState::Unreachable))
                .map(|t| t.id.as_str().to_string())
        });
        let mut now = 0;
        let attaching = Attaching { me: link.me, terminal: &terminal, cols, rows, screen, history };
        for event in self.mapper.attached(attaching) {
            now += queue(&mut self.owed, &mut self.pending, event);
        }
        self.open.set(Some((link, &key)));
        (Channel { link: link.clone(), number: channel, inbox, key }, now)
    }

    async fn run(mut self, first: Channel) {
        let mut channel = first;
        loop {
            match self.connected(&mut channel).await {
                Ended::Done => break,
                Ended::Lost => {}
            }
            self.owed.forget();
            match self.reconnect(&channel.link).await {
                Some(fresh) => channel = fresh,
                None => break,
            }
        }
        self.drain().await;
    }

    /// Hand the app every event still waiting, then nothing more comes. A
    /// close asked meanwhile is answered at once: there is no channel left.
    async fn drain(&mut self) {
        while !self.pending.is_empty() {
            tokio::select! {
                permit = self.events.reserve() => {
                    let Ok(permit) = permit else { return };
                    hand_one(permit, &mut self.pending);
                }
                command = self.commands.recv() => match command {
                    Some(Command::Close(done)) => {
                        let _ = done.send(());
                        return;
                    }
                    None => return,
                    // Nothing else reaches it now.
                    Some(_) => {}
                },
            }
        }
    }

    async fn connected(&mut self, channel: &mut Channel) -> Ended {
        // Set once the terminal ended or the channel closed: what waits
        // goes to the app, then the attachment ends.
        let mut ending = false;
        // Keys typed while the machine isn't answering, not sent yet: merged,
        // and kept here (but for full messages) until it is heard again.
        // Never sent on another connection. While it answers, each input
        // goes as it came: where one write ends matters to a terminal.
        let mut keys = Keys::default();
        loop {
            if ending && self.pending.is_empty() {
                return Ended::Done;
            }
            match self.next_step(channel, &mut keys, ending).await {
                Step::Carry => {}
                Step::Ending => ending = true,
                Step::Done => return Ended::Done,
                Step::Lost => return Ended::Lost,
            }
        }
    }

    /// Wait for the next thing to happen while connected, and do it.
    async fn next_step(&mut self, channel: &mut Channel, keys: &mut Keys, ending: bool) -> Step {
        match self.wake(channel, keys, ending).await {
            Woke::Call(command) => self.call(command, channel, keys, ending).await,
            Woke::Settled => {
                self.say_where_it_looks(channel).await;
                Step::Carry
            }
            Woke::Heard(changed) => {
                self.heard(changed, channel, keys).await;
                Step::Carry
            }
            Woke::Message(msg) => self.take_message(msg, channel, keys).await,
            Woke::Handed => Step::Carry,
            // The app dropped the attachment (a channel ending is
            // closed already).
            Woke::AppGone => {
                if !ending {
                    send_keys(channel, keys.all()).await;
                    close(&self.open, channel).await;
                }
                Step::Done
            }
            Woke::Fed => {
                let freed = self.owed.fed(self.fed.take());
                grant(channel, freed).await;
                Step::Carry
            }
        }
    }

    /// Wait for whatever comes first while connected: a call, a look that
    /// stayed, news of the machine while keys wait, a message, room for an
    /// event waiting (one is handed on at once), or the app feeding its
    /// screen.
    async fn wake(&mut self, channel: &mut Channel, keys: &Keys, ending: bool) -> Woke {
        let fed = self.fed.clone();
        tokio::select! {
            command = self.commands.recv() => Woke::Call(command),
            _ = sleep_until(self.settles), if !ending && self.settles.is_some() => Woke::Settled,
            heard = self.state.changed(), if !ending && !keys.is_empty() => Woke::Heard(heard),
            msg = channel.inbox.recv(), if !ending => Woke::Message(msg),
            permit = self.events.reserve(), if !self.pending.is_empty() => match permit {
                Ok(permit) => {
                    hand_one(permit, &mut self.pending);
                    Woke::Handed
                }
                Err(_) => Woke::AppGone,
            },
            _ = fed.more.notified() => Woke::Fed,
        }
    }

    /// A change of where its person looks has stayed: say it, if it is
    /// still a change.
    async fn say_where_it_looks(&mut self, channel: &Channel) {
        self.settles = None;
        if self.looking != self.told_looking {
            self.told_looking = self.looking;
            let looking = ClientMsg::Looking { looking: self.looking };
            let _ = channel.link.send(channel.number, &looking).await;
        }
    }

    /// How the machine is doing changed while keys typed blind wait: they
    /// go once it answers, or once nothing tells how it is any more.
    async fn heard(&mut self, changed: Result<(), watch::error::RecvError>, channel: &Channel, keys: &mut Keys) {
        if changed.is_err() || !matches!(*self.state.borrow_and_update(), MachineState::NotAnswering) {
            send_keys(channel, keys.all()).await;
        }
    }

    /// What came on the channel (`None`: its connection ended), queued
    /// for the app.
    async fn take_message(&mut self, msg: Option<ServerMsg>, channel: &Channel, keys: &mut Keys) -> Step {
        let Some(msg) = msg else {
            self.fail_pending_mic(Error::Disconnected);
            self.open.set(None);
            return Step::Lost;
        };
        if self.resolve_pending_mic(&msg) {
            return Step::Carry;
        }
        let (events, after) = self.mapper.message(msg);
        let mut now = 0;
        for event in events {
            now += queue(&mut self.owed, &mut self.pending, event);
        }
        grant(channel, now).await;
        match after {
            After::Carry => Step::Carry,
            // The channel waits to be closed, so its number
            // never goes to another terminal while something
            // sent for this one could still reach it.
            After::End => {
                close(&self.open, channel).await;
                *keys = Keys::default();
                Step::Ending
            }
            // Closed without being asked: the session was left,
            // or taken away, saying why.
            After::Closed => {
                self.fail_pending_mic(Error::Closed);
                self.open.closed();
                self.pending.push(Event::Detached(self.mapper.notice.take()));
                *keys = Keys::default();
                Step::Ending
            }
        }
    }

    fn resolve_pending_mic(&mut self, msg: &ServerMsg) -> bool {
        let Some((wait_id, _)) = self.pending_mic_start.as_ref() else { return false };
        match msg {
            ServerMsg::MicStarted { id, started } if id == wait_id => {
                if let Some((_, reply)) = self.pending_mic_start.take() {
                    let _ = reply.send(Ok(started.clone()));
                }
                true
            }
            ServerMsg::Error { id: Some(id), message } if id == wait_id => {
                if let Some((_, reply)) = self.pending_mic_start.take() {
                    let _ = reply.send(Err(Error::Refused(message.clone())));
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn fail_pending_mic(&mut self, error: Error) {
        if let Some((_, reply)) = self.pending_mic_start.take() {
            let _ = reply.send(Err(error));
        }
    }
}

/// What woke a connected attachment.
// Boxing the message would cost an allocation for each one the channel
// brings, for a value that only passes from one call to the next.
#[allow(clippy::large_enum_variant)]
enum Woke {
    /// A call of the app's (`None`: it dropped the attachment).
    Call(Option<Command>),
    /// A change of where its person looks has stayed.
    Settled,
    /// How the machine is doing changed (`Err`: nothing tells it any more).
    Heard(Result<(), watch::error::RecvError>),
    /// A message on the channel (`None`: its connection ended).
    Message(Option<ServerMsg>),
    /// An event waiting was handed to the app.
    Handed,
    /// The app dropped the attachment.
    AppGone,
    /// The app fed its screen.
    Fed,
}

/// What a connected stretch does after one thing happened.
enum Step {
    /// Carry on.
    Carry,
    /// The terminal ended or the channel closed: what waits goes to the
    /// app, then the attachment ends.
    Ending,
    /// Detached, or the app is gone: stop.
    Done,
    /// The connection ended: attach again on the next.
    Lost,
}

/// Hand the app the next event waiting, on the room `permit` holds.
fn hand_one(permit: mpsc::Permit<'_, Event>, pending: &mut Pending) {
    if let Some(event) = pending.pop() {
        permit.send(event);
    }
}
