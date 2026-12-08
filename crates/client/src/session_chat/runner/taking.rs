//! Taking what the watch passes: each item kept in one
//! step and said taken once kept, a welcome that came before the machine
//! said this home is joining kept until it does, and nothing this home
//! reported it can't follow ever said taken.

use super::{Runner, Stop};
use crate::chat::{self, DeviceKey, Item, Refusal};
use crate::session_chat::events::ChatEvent;
use crate::session_chat::outcomes::NotAccepted;
use crate::session_chat::status::Standing;
use crate::session_chat::work::take::{Admits, ItemTold, Took};

/// A welcome offered to a person here, as it waits for one.
pub(super) struct Offer {
    welcome: Item,
    /// The device whose commit added this home.
    by: DeviceKey,
    /// `by` is the session's machine's own device.
    the_machine: bool,
    /// The chat the status named this home joining as it was offered.
    pub(super) into: Vec<u8>,
}

/// A welcome that came before the status saying this home joins with it, as it
/// waits for one.
pub(super) struct Early {
    welcome: Item,
    /// The chat the status named as it came, if any: let go once a
    /// status names another, never taken against that one.
    into: Option<Vec<u8>>,
}

impl Early {
    /// Whether it waits still once the chat's status is `status`: unless
    /// that names another chat, or none, than the one it came with.
    pub(super) fn waits_with(&self, status: &chat::Status) -> bool {
        let Some(into) = &self.into else { return true };
        status.open().is_some_and(|info| info.id == *into)
    }
}

impl Offer {
    /// Where a home stands while it waits for a person here.
    fn standing(&self) -> Standing {
        Standing::Offered { by: self.by, the_machine: self.the_machine }
    }
}

impl Runner {
    /// Takes an item, keeps it, says so to the machine, and does what is
    /// due after it: a welcome taken puts this home in the chat, which
    /// the machine may have told before it was taken.
    pub(super) async fn on_item(&mut self, item: Item) -> Result<(), Stop> {
        let (order, welcome) = (item.order, matches!(item.what, chat::Passed::Welcome(_)));
        let told = self.told.as_ref().and_then(chat::Status::open).map(|info| (info.id.clone(), info.epoch, info.you));
        if !welcome && (self.offered.is_some() || self.early_welcome.is_some()) {
            self.hold_after_welcome(told.map(|(chat, ..)| chat), item);
            self.taken_through(order);
            return self.up_to_date().await;
        }
        let of = told.clone();
        let kept = item.clone();
        let admits = self.admits(welcome).await;
        let took = self
            .step(move |step| {
                let told = of.as_ref().map(|(chat, epoch, you)| ItemTold { chat, epoch: *epoch, you: *you, admits });
                step.take(&item, told.as_ref())
            })
            .await?;
        let reported = match &took {
            // Kept until a status says this home joins with it.
            Took::Early => {
                self.early_welcome = Some(Early { welcome: kept, into: told.map(|(chat, ..)| chat) });
                return Ok(());
            }
            // Kept until a person accepts it: never said taken.
            Took::Offered { by, the_machine } => {
                let into = told.map(|(chat, ..)| chat).unwrap_or_default();
                let offer = Offer { welcome: kept, by: *by, the_machine: *the_machine, into };
                let standing = offer.standing();
                self.offered = Some(offer);
                return self.stand(standing).await;
            }
            Took::Taken => false,
            Took::Refused(refused) => {
                self.tell(ChatEvent::Refused(refused.clone()))?;
                false
            }
            Took::Reported(refused) => {
                refused.clone().map(|refused| self.tell(ChatEvent::Refused(refused))).transpose()?;
                true
            }
        };
        // A welcome that wasn't joined takes nothing held after it along.
        if welcome && took != Took::Taken {
            self.after_welcome = None;
        }
        self.tell_kept();
        // Unsaid when the connection ended, or with no chat told to name:
        // the item comes again on the next, and is taken once. One this
        // home reported it can't follow is never said taken.
        if let Some((chat, ..)) = told.filter(|_| !reported) {
            self.say_taken(chat, order).await;
        }
        self.taken_through(order);
        if welcome && took == Took::Taken {
            self.take_after_welcome().await?;
        }
        // Gave the chat up: the machine is told at the next look.
        if welcome || reported {
            self.look_again().await?;
        } else {
            self.work_due().await?;
            self.retry_sends().await?;
        }
        self.up_to_date().await
    }

    /// The machine says this home is joining: the welcome that came before
    /// it said so is taken now; else it comes on the watch. One offered to
    /// a person here still waits for them, whatever changed in the chat
    /// meanwhile: the home stands offered.
    pub(super) async fn join(&mut self) -> Result<(), Stop> {
        if let Some(offer) = &self.offered {
            return self.stand(offer.standing()).await;
        }
        self.stand(Standing::Joining).await?;
        match self.early_welcome.take() {
            Some(early) => Box::pin(self.on_item(early.welcome)).await,
            None => Ok(()),
        }
    }

    /// The chat's status is `status` now: a welcome kept waits on only if
    /// it may still be taken. An offered one waits only while the machine
    /// says this home joins the chat it is into (another client of the
    /// home may have joined it, or the chat moved on); one come before its
    /// status, only while no status names another chat.
    pub(super) fn welcomes_wait_with(&mut self, status: &chat::Status) {
        let joining = |chat: &[u8]| {
            status.open().is_some_and(|info| info.id == chat && matches!(info.you, chat::Standing::Joining { .. }))
        };
        if self.offered.as_ref().is_some_and(|offer| !joining(&offer.into)) {
            self.offered = None;
        }
        if self.early_welcome.as_ref().is_some_and(|early| !early.waits_with(status)) {
            self.early_welcome = None;
        }
    }

    /// Tells the machine everything of `chat` through `order` was taken.
    /// Refused `NotKept` or `Restarting`, it is said again at the
    /// machine's `ChatAgain` (the caller told the machine is away, as it
    /// hands over).
    pub(super) async fn say_taken(&mut self, chat: Vec<u8>, order: u64) {
        let answer = self.core.chat_taken(&self.place.session, &chat, order).await;
        self.taken_unsaid = match answer {
            Ok(Err(Refusal::NotKept)) => Some((chat, order)),
            Ok(Err(Refusal::Restarting)) => {
                self.away_untold = true;
                Some((chat, order))
            }
            _ => None,
        };
    }

    /// A person here accepts the welcome offered from `device`: a
    /// device not the session's machine's own is known for that chat from
    /// then on; the machine's own lets in that welcome alone. The welcome
    /// is taken again, joined now.
    pub(super) async fn accept(&mut self, device: DeviceKey) -> Result<Result<(), NotAccepted>, Stop> {
        let Some(Offer { welcome, by, .. }) = self.offered.take_if(|offer| offer.by == device) else {
            return Ok(Err(NotAccepted::NotOffered));
        };
        let chat = self.told.as_ref().and_then(chat::Status::open).map(|info| info.id.clone());
        // The machine's own device is never written as known.
        if let (false, Some(chat)) = (by == self.place.machine, chat) {
            self.step(move |step| step.accepted(&chat, by)).await?;
        }
        self.accepting = Some(by);
        self.on_item(welcome).await.map(Ok)
    }

    /// What this home goes on to take an item: who let it in, asked of
    /// its daemon now (only a welcome reads it), and the device whose
    /// welcome a person here accepted just now.
    async fn admits(&mut self, welcome: bool) -> Admits {
        let letter = if welcome { self.letter().await } else { None };
        Admits { letter, accepted_now: self.accepting.take() }
    }

    /// The device this home's letter names for the session, if any, as
    /// its daemon keeps it now.
    async fn letter(&self) -> Option<DeviceKey> {
        let session = yori_proto::parse_id(&self.place.session)?;
        self.core.letter_for(session).await
    }

    /// Holds `item`, passed after a welcome that waits, for when it is
    /// joined: of the chat `chat` the status names.
    fn hold_after_welcome(&mut self, chat: Option<Vec<u8>>, item: Item) {
        let Some(chat) = chat else { return };
        match &mut self.after_welcome {
            Some((held_for, items)) if *held_for == chat => items.push(item),
            _ => self.after_welcome = Some((chat, vec![item])),
        }
    }

    /// The welcome is joined, here or by another client of the home: what
    /// came after it, of the chat this home is in now, is taken now, in
    /// order.
    pub(super) async fn take_after_welcome(&mut self) -> Result<(), Stop> {
        let Some((chat, items)) = self.after_welcome.take() else { return Ok(()) };
        let joined = self.told.as_ref().and_then(chat::Status::open).is_some_and(|info| info.id == chat);
        for item in items.into_iter().filter(|_| joined) {
            Box::pin(self.on_item(item)).await?;
        }
        Ok(())
    }
}
