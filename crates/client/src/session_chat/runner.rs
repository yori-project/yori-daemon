//! A session's chat, run for one [`super::SessionChat`] on the client's
//! runtime: it watches the chat on the session's
//! machine, does every step its status and items call for (opening the
//! chat, giving key packages, taking what is held, committing, adding
//! the devices this home let in and passing them the history), says what
//! was kept as it is, and sends and adds as its caller asks.
//!
//! Every step runs on a blocking thread under the chat folder's lock
//! ([`super::work::step`]); the network is asked only between steps, so
//! no client of the home holds the lock while it waits on a machine. An
//! item is said taken only once a step kept it.

mod again;
mod caught_up;
#[cfg(feature = "test-hooks")]
mod cut_pass;
mod due;
mod open;
mod pacing;
mod requests;
mod standing;
mod start;
mod taking;
mod telling;
mod tries;
mod untold;

pub(crate) use start::{Start, start};

use super::events::{ChatEvent, Failure};
use super::folder::kept_chat::kept_reader::KeptReader;
use super::outcomes::{NotAccepted, NotAdded, NotRemoved, NotSent, Passing, Said};
use super::status::{ChatStatus, Standing};
use super::work::look::{Look, Told};
use super::work::say::InFlight;
use super::work::step::{Place, Step};
use crate::Error;
use crate::chat::{self, DeviceKey, End, Event, Item, Refusal};
use crate::v17::Core;
use pacing::Pacing;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};
use untold::Untold;
use yori_chat::{Clock, Text};

/// What the caller asks of the chat.
pub(crate) enum Command {
    Send {
        text: Text,
        reply: oneshot::Sender<Result<Result<Said, NotSent>, Error>>,
    },
    Add {
        device: DeviceKey,
        reply: oneshot::Sender<Result<Result<(), NotAdded>, Error>>,
    },
    Remove {
        device: DeviceKey,
        reply: oneshot::Sender<Result<Result<(), NotRemoved>, Error>>,
    },
    Accept {
        device: DeviceKey,
        reply: oneshot::Sender<Result<Result<(), NotAccepted>, Error>>,
    },
    Passing {
        device: DeviceKey,
        reply: oneshot::Sender<Passing>,
    },
    Drop {
        reply: oneshot::Sender<Result<Result<(), Refusal>, Error>>,
    },
    Read {
        through: u64,
        reply: oneshot::Sender<Result<(), Error>>,
    },
    /// Tests only: stop as a client that died while sending would.
    #[cfg(feature = "test-hooks")]
    Die {
        text: Text,
        dying: super::Dying,
        reply: oneshot::Sender<()>,
    },
}

/// What a runner hears from: the chat's watch on the session's machine,
/// and its caller.
pub(crate) struct Heard {
    pub(crate) watch: mpsc::Receiver<Event>,
    pub(crate) commands: mpsc::Receiver<Command>,
}

/// Why the runner stops.
pub(crate) enum Stop {
    /// Its caller dropped the chat, or the client is gone.
    Dropped,
    /// It told its caller why, and nothing follows.
    Told,
}

/// A send that waits for the chat to settle: a change the chat must
/// commit, or a commit ordered first.
struct Waiting {
    text: Text,
    reply: oneshot::Sender<Result<Result<Said, NotSent>, Error>>,
    tries: u32,
    /// Its last seal, which the machine refused as stale: set aside until
    /// it is sealed again in its place.
    stale: Option<Stale>,
}

/// A seal the machine refused to be sealed again in a later epoch
/// ([`chat::Refusal::seal_again_in`]), and that refusal: sealed again once
/// this home's state is in that epoch.
#[derive(Clone)]
struct Stale {
    sealed: InFlight,
    /// Boxed: a refusal may carry the machine's words.
    refusal: Box<Refusal>,
}

pub(crate) struct Runner {
    core: Arc<Core>,
    place: Place,
    clock: Arc<dyn Clock>,
    /// The caller's queue, sent to only when it has room ([`telling`]).
    events: mpsc::Sender<ChatEvent>,
    /// What the caller hasn't been told, while its queue is full.
    untold: Untold,
    /// How far what was kept has been read to be told.
    reader: KeptReader,
    /// The chat's status as the machine told it last.
    told: Option<chat::Status>,
    standing: Option<Standing>,
    /// The status told last.
    status_told: Option<ChatStatus>,
    /// The machine refused this home's chat as no owner's: it waits for
    /// an owner's device to open one, and asks no more until one has.
    unopened: bool,
    /// Waiting devices not to fetch a key package for again until the
    /// status changes: none could be had.
    skip: Vec<DeviceKey>,
    /// How each pass of the chat on to a device this client made ended
    /// (`true`: whole).
    passed_here: Vec<(DeviceKey, bool)>,
    /// The terminal this client's connection was made from, once its
    /// machine was asked (`Some(None)`: none).
    caller: Option<Option<crate::orchestrate::Placed>>,
    /// The order of the newest item that waited for this home when the
    /// machine last answered, until it is taken (0 once it is), and
    /// `None` once the caller was told it is up to date.
    waited: Option<u64>,
    sends: Vec<Waiting>,
    /// When each kind of request refused as passing is asked again.
    pacing: Pacing,
    /// When a kind the machine said may be asked again may be: the
    /// runner looks again then.
    retry_at: Option<std::time::Instant>,
    /// The chat and order last said taken that the machine refused
    /// `NotKept` or `Restarting`: said again at its `ChatAgain`.
    taken_unsaid: Option<(Vec<u8>, u64)>,
    /// A welcome that came before the status saying this home joins with
    /// it: taken once one does, never said taken before; let
    /// go once a status names another chat than the one it came with, and
    /// one no such status follows lapses, as an away device's items do.
    early_welcome: Option<taking::Early>,
    /// The welcome offered to a person here: kept until a person
    /// accepts it, never said taken, and let go once the status names
    /// another chat.
    offered: Option<taking::Offer>,
    /// The device whose offered welcome a person accepted just now: that
    /// welcome alone is joined from it.
    accepting: Option<DeviceKey>,
    /// What the watch passed after a welcome that waits (offered, or come
    /// before its status), with the chat it was told of: left alone,
    /// never said taken (saying it would say the welcome was), and taken
    /// once that welcome is joined.
    after_welcome: Option<(Vec<u8>, Vec<Item>)>,
    /// The machine refused a request `Restarting`, and the caller isn't
    /// told yet that it is away.
    away_untold: bool,
    /// Tests only: cut the connection as the next pass begins
    /// ([`cut_pass::CUT_PASS_VAR`]).
    #[cfg(feature = "test-hooks")]
    cut_pass: bool,
    /// Tests only: the connection is cut until passing is next asked.
    #[cfg(feature = "test-hooks")]
    cut_held: bool,
}

impl Runner {
    pub(crate) fn new(core: Arc<Core>, place: Place, clock: Arc<dyn Clock>, events: mpsc::Sender<ChatEvent>) -> Runner {
        Runner {
            core,
            place,
            clock,
            events,
            untold: Untold::default(),
            reader: KeptReader::default(),
            told: None,
            standing: None,
            status_told: None,
            unopened: false,
            skip: Vec::new(),
            passed_here: Vec::new(),
            caller: None,
            waited: None,
            sends: Vec::new(),
            pacing: Pacing::default(),
            retry_at: None,
            taken_unsaid: None,
            early_welcome: None,
            offered: None,
            accepting: None,
            after_welcome: None,
            away_untold: false,
            #[cfg(feature = "test-hooks")]
            cut_pass: cut_pass::asked(),
            #[cfg(feature = "test-hooks")]
            cut_held: false,
        }
    }

    /// Runs the chat on its watch until its caller drops it or the watch
    /// ends, then tells what is left to tell. What waits to be told goes
    /// first, as the caller has room: so a caller that reads is told each
    /// thing about as it happens, and one that doesn't never holds the
    /// runner up.
    async fn run(mut self, Heard { mut watch, mut commands }: Heard) {
        loop {
            let retry_at = self.retry_at;
            let going = tokio::select! {
                biased;
                room = Runner::room(self.events.clone()), if !self.untold.is_empty() => self.tell_next(room).await,
                event = watch.recv() => self.on_event(event, &mut watch).await,
                () = again::until(retry_at), if retry_at.is_some() => self.retry_due().await,
                // The chat was dropped while a handle to its requests lives
                // on: its work stops, and each request answers it closed
                // (its reply dropped unanswered).
                command = commands.recv() => match command {
                    Some(_) if self.events.is_closed() => Err(Stop::Dropped),
                    Some(command) => self.on_command(command).await,
                    None => Err(Stop::Dropped),
                },
                () = self.events.closed() => Err(Stop::Dropped),
            };
            let going = going.and_then(|()| self.tell_away_if_due());
            match going {
                Ok(()) => {}
                Err(Stop::Told) => return self.tell_the_rest(commands).await,
                Err(Stop::Dropped) => return,
            }
        }
    }

    async fn on_event(&mut self, event: Option<Event>, watch: &mut mpsc::Receiver<Event>) -> Result<(), Stop> {
        match event.ok_or(Stop::Dropped)? {
            Event::Watching { status, held, .. } => self.on_watching(status, held).await,
            Event::News(status) => self.on_status(status).await,
            Event::Again(_) => self.on_again().await,
            Event::Item(item) => self.on_item(item).await,
            Event::Away => self.tell(ChatEvent::Away),
            Event::Ended(End::NewKey) => self.new_key(watch).await,
            Event::Ended(end) => self.on_end(end).await,
        }
    }

    /// The machine has a new device key: the chats that named the old
    /// one are gone, and so are their sessions, as this home keeps them.
    /// Watched again as the new one's.
    async fn new_key(&mut self, watch: &mut mpsc::Receiver<Event>) -> Result<(), Stop> {
        self.step(|step| step.machine_gone()).await?;
        let machine = match self.core.machine_key() {
            Ok(machine) => machine,
            Err(error) => return self.end_failed(error),
        };
        self.place.machine = machine;
        (self.told, self.standing, self.status_told) = (None, None, None);
        *watch = start::watch(&self.core, &self.place.session);
        Ok(())
    }

    async fn on_command(&mut self, command: Command) -> Result<(), Stop> {
        match command {
            Command::Send { text, reply } => self.send(Waiting { text, reply, tries: 0, stale: None }).await,
            Command::Passing { device, reply } => {
                let passing = self.passing(device).await?;
                let _ = reply.send(passing);
                Ok(())
            }
            #[cfg(feature = "test-hooks")]
            Command::Die { text, dying, reply } => self.die_sending(text, dying, reply).await,
            Command::Add { device, reply } => {
                let added = self.add(device).await?;
                let _ = reply.send(added);
                Ok(())
            }
            Command::Remove { device, reply } => {
                let removed = self.remove(device).await?;
                let _ = reply.send(removed);
                Ok(())
            }
            Command::Accept { device, reply } => {
                let accepted = self.accept(device).await?;
                let _ = reply.send(Ok(accepted));
                Ok(())
            }
            // Never asked again by the runner, whatever answers it.
            Command::Drop { reply } => {
                let _ = reply.send(self.core.drop_chat(&self.place.session).await);
                Ok(())
            }
            Command::Read { through, reply } => {
                let _ = reply.send(self.read(through).await);
                Ok(())
            }
        }
    }

    /// The chat's status changed: where this home stands, what it does
    /// about it, and what is due once it is in the chat.
    async fn on_status(&mut self, status: chat::Status) -> Result<(), Stop> {
        self.held_no_more(&status);
        self.welcomes_wait_with(&status);
        self.told = Some(status);
        self.skip.clear();
        self.look_again().await?;
        if self.offered.is_none() && self.early_welcome.is_none() {
            self.take_after_welcome().await?;
        }
        self.up_to_date().await
    }

    /// Looks at the chat as the machine told it last: where this home
    /// stands, what it does about it, and what is due once it is in.
    async fn look_again(&mut self) -> Result<(), Stop> {
        let Some(told) = self.told.clone() else { return Ok(()) };
        self.unopened &= told.open().is_none();
        if self.unopened {
            return self.stand(Standing::Unopened).await;
        }
        let dialed = self.dialed().await;
        let look = self.step(move |step| step.look(&Told { chat: &told.chat, dialed: dialed.as_deref() })).await?;
        let standing = match look {
            Look::Open { chat, public_state } => return self.open(chat, public_state).await,
            Look::Give(packages) => self.give(packages).await?,
            Look::CannotFollow { chat, epoch, why } => self.cannot_follow(&chat, epoch, why).await?,
            Look::Join => return self.join().await,
            Look::Stand(standing) => standing,
            Look::Inside => Standing::Inside,
        };
        self.stand(standing).await?;
        self.work_due().await?;
        // Up to date on this connection, what was set aside unordered is
        // posted again whenever posting may be asked (after a `ChatAgain`
        // among it); before then, `up_to_date` posts it.
        if self.waited.is_none() {
            self.post_again().await?;
        }
        self.retry_sends().await
    }

    /// The watch ended. Every typed signal that this home's role is over
    /// gives the chat up by one rule: the session's end, the role's
    /// loss, a watch or request by the session's id refused; the machine cutting this
    /// home off, for every session of it at once.
    async fn on_end(&mut self, end: End) -> Result<(), Stop> {
        match end {
            End::SessionEnded | End::NoRole | End::NoSession => self.step(|step| step.session_gone()).await?,
            End::CutOff { .. } => self.step(|step| step.machine_gone()).await?,
            End::NewKey | End::Refused(_) | End::Failed(_) => {}
        }
        self.tell(ChatEvent::Ended(end))?;
        Err(Stop::Told)
    }

    /// Runs `work` as one step, on a blocking thread: it may wait for
    /// another client of the home to let go of the folder. What a step that
    /// succeeded has to tell is told; a step that failed is told, and the
    /// runner stops.
    async fn step<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Step<'_>) -> Result<T, Failure> + Send + 'static,
    ) -> Result<T, Stop> {
        let (place, clock) = (self.place.clone(), self.clock.clone());
        let done = tokio::task::spawn_blocking(move || Step::run(&place, clock, work)).await;
        let failure = match done {
            Ok(Ok((value, told))) => {
                told.into_iter().try_for_each(|event| self.tell(event))?;
                return Ok(value);
            }
            Ok(Err(failure)) => failure,
            Err(_) => return Err(Stop::Dropped),
        };
        self.tell(ChatEvent::Failed(failure))?;
        Err(Stop::Told)
    }
}
