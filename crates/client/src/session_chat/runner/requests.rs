//! What the caller asks of the chat: sending a message,
//! adding a waiting device, and saying what its person read.

use super::due::{Added, Unposted};
use super::pacing::Kind;
use super::tries::{self, Next, Tried};
use super::{Runner, Stale, Stop, Waiting};
use crate::Error;
use crate::chat::{self, DeviceKey, Post, Refusal};
use crate::orchestrate::Placed;
use crate::session_chat::outcomes::{NotAdded, NotRemoved, NotSent, Passing, Said};
use crate::session_chat::work::say::{InFlight, Sealed};
use yori_chat::Origin;

impl Runner {
    /// Says this home's person read the open chat through `through`, asked
    /// once: whatever the machine answers changes nothing here, and with no
    /// chat open nothing is asked.
    pub(super) async fn read(&self, through: u64) -> Result<(), Error> {
        let Some(info) = self.told.as_ref().and_then(chat::Status::open) else { return Ok(()) };
        self.core.chat_read(&self.place.session, &info.id, through).await.map(|_refused_or_done| ())
    }

    /// Sends a message, or holds it until the chat has moved on, as it
    /// must first: a change to commit, or a commit ordered before it.
    pub(super) async fn send(&mut self, waiting: Waiting) -> Result<(), Stop> {
        // Not known yet whether this home is in the chat: the first
        // status says.
        if self.standing.is_none() {
            self.sends.push(waiting);
            return Ok(());
        }
        let tried = self.try_send(&waiting).await?;
        match tries::after(waiting, tried) {
            Next::Answer(waiting, answer) => {
                let _ = waiting.reply.send(answer);
            }
            Next::Hold(waiting) => self.sends.push(waiting),
            Next::Busy(waiting) => {
                if let Some(Stale { sealed, .. }) = waiting.stale {
                    self.step(move |step| step.seal_again_given_up(&sealed)).await?;
                }
                let _ = waiting.reply.send(Ok(Err(NotSent::ChatBusy)));
            }
        }
        Ok(())
    }

    /// Sends again what waited for the chat to move on.
    pub(super) async fn retry_sends(&mut self) -> Result<(), Stop> {
        for waiting in std::mem::take(&mut self.sends) {
            self.send(waiting).await?;
        }
        Ok(())
    }

    async fn try_send(&mut self, waiting: &Waiting) -> Result<Tried, Stop> {
        let text = waiting.text.clone();
        let origin = match self.origin().await {
            Ok(origin) => origin,
            Err(error) => return Ok(Tried::Done(Err(error))),
        };
        let sealed = match waiting.stale.clone() {
            None => self.step(move |step| step.seal(text, origin)).await?,
            Some(Stale { sealed, refusal }) => {
                let sealed_again = self.step(move |step| step.seal_again(&sealed, text, origin)).await?;
                match tries::sealed_again(sealed_again, *refusal) {
                    Ok(sealed) => sealed,
                    Err(tried) => return Ok(tried),
                }
            }
        };
        match sealed {
            Sealed::Ciphertext(in_flight) => self.post_message(in_flight).await,
            Sealed::ChangeWaits => {
                self.work_due().await?;
                Ok(Tried::Again)
            }
            Sealed::NotInChat => {
                let standing = self.standing.unwrap_or(crate::session_chat::status::Standing::Waiting);
                Ok(Tried::Done(Ok(Err(NotSent::NotInChat(standing)))))
            }
        }
    }

    /// Where a message sent now says it was written: the
    /// terminal this client's connection was made from, as its machine
    /// says (asked once), by its title as the list has it now, else its
    /// address; none outside every terminal.
    async fn origin(&mut self) -> Result<Option<Origin>, Error> {
        let caller: &Option<Placed> = match &self.caller {
            Some(caller) => caller,
            None => self.caller.insert(self.core.caller().await?),
        };
        let Some(placed) = caller else { return Ok(None) };
        let sessions = self.core.subscribe().borrow().clone();
        let title =
            crate::v17::sessions::find(&sessions, placed.id.as_str()).and_then(|terminal| terminal.title.clone());
        Ok(Origin::new(title.as_deref().filter(|title| !title.is_empty()).unwrap_or(&placed.address)))
    }

    /// Posts a sealed message: kept once the machine ordered it. One the
    /// machine didn't answer stays set aside: if it was ordered, it comes
    /// back on the watch and is kept then; if not, it is posted again once
    /// this client is up to date. A refusal shows the machine never took
    /// it: this is the first time it was given these bytes. Whatever the
    /// answer, what another client of the home kept of it as it gave the
    /// chat up says it from then on.
    async fn post_message(&mut self, in_flight: InFlight) -> Result<Tried, Stop> {
        let session = self.place.session.clone();
        let post = Post::ToChat(in_flight.ciphertext().to_vec());
        let answer = self.core.post_chat(&session, post).await;
        self.heard(Kind::Post, &answer);
        let refusal = match answer {
            Ok(Ok(posted)) => {
                self.step(move |step| step.ordered(&in_flight, posted)).await?;
                self.tell_kept();
                return Ok(Tried::Done(Ok(Ok(Said { order: posted.order, at: posted.at }))));
            }
            // The machine is handing over and took nothing: the message
            // stays set aside, posted again on the next connection or once
            // the machine says it carries on, as one never answered is.
            Ok(Err(Refusal::Restarting)) => return Ok(Tried::Done(Err(Error::Disconnected))),
            Ok(Err(refusal)) => refusal,
            Err(error) => return Ok(Tried::Done(Err(error))),
        };
        // Refused to be sealed again in a later epoch (stale, or while a
        // removal waits for its commit), it stays set aside until it is
        // sealed again in its place; refused for good, it is taken out.
        // Either way, not when another client of the home kept it
        // already: then it isn't sealed again.
        if let Some(relay_epoch) = refusal.seal_again_in() {
            let still = in_flight.clone();
            if self.step(move |step| step.refused_as_stale(&still, relay_epoch)).await? {
                return Ok(Tried::Stale(Stale { sealed: in_flight, refusal: Box::new(refusal) }));
            }
            self.tell_kept();
            return Ok(Tried::Done(Ok(Err(NotSent::Refused(refusal)))));
        }
        self.step(move |step| step.refused(&in_flight)).await?;
        self.tell_kept();
        Ok(Tried::Done(Ok(Err(NotSent::Refused(refusal)))))
    }

    /// Tests only: dies as a client sending `text` would at the moment
    /// `dying` says: the message sealed and set aside, and posted or not,
    /// then nothing more.
    #[cfg(feature = "test-hooks")]
    pub(super) async fn die_sending(
        &mut self,
        text: yori_chat::Text,
        dying: crate::session_chat::Dying,
        reply: tokio::sync::oneshot::Sender<()>,
    ) -> Result<(), Stop> {
        if let Sealed::Ciphertext(in_flight) = self.step(move |step| step.seal(text, None)).await?
            && dying == crate::session_chat::Dying::BeforeHearingBack
        {
            let _ = self.core.post_chat(&self.place.session, Post::ToChat(in_flight.ciphertext().to_vec())).await;
        }
        let _ = reply.send(());
        Err(Stop::Dropped)
    }

    /// How passing the chat on to `device` went, now that this client is
    /// through with what it was doing.
    pub(super) async fn passing(&mut self, device: DeviceKey) -> Result<Passing, Stop> {
        if let Some((_, whole)) = self.passed_here.iter().rev().find(|(to, _)| *to == device) {
            return Ok(Passing::Here { whole: *whole });
        }
        let adding = self.step(move |step| step.is_adding(&device)).await?;
        #[cfg(feature = "test-hooks")]
        if std::mem::take(&mut self.cut_held) {
            self.core.hold(false);
        }
        Ok(if adding { Passing::Unfinished } else { Passing::ByAnotherClient })
    }

    /// Removes `device` at a person's word: its commit is posted, and
    /// it is out once the commit comes back. Refused for good, or as
    /// passing, it is withdrawn: a person asks again.
    pub(super) async fn remove(&mut self, device: DeviceKey) -> Result<Result<Result<(), NotRemoved>, Error>, Stop> {
        let post = match self.step(move |step| step.begin_remove(device)).await? {
            Ok(post) => post,
            Err(not_removed) => return Ok(Ok(Err(not_removed))),
        };
        Ok(match self.post_change(post).await? {
            Ok(()) => Ok(Ok(())),
            Err(Unposted::Refused(refusal)) => Ok(Err(NotRemoved::Refused(refusal))),
            Err(Unposted::Unanswered(error)) => Err(error),
            Err(Unposted::Passing(refusal)) => {
                self.step(|step| step.withdraw()).await?;
                Ok(Err(NotRemoved::Refused(refusal)))
            }
        })
    }

    /// Adds `device`, a waiting device, at a person's word: its add is
    /// posted, and it is in the chat once the commit comes back.
    pub(super) async fn add(&mut self, device: DeviceKey) -> Result<Result<Result<(), NotAdded>, Error>, Stop> {
        let Some(info) = self.inside() else { return Ok(Ok(Err(NotAdded::NotInChat))) };
        if !info.waiting.contains(&device) {
            return Ok(Ok(Err(NotAdded::NotWaiting)));
        }
        Ok(match self.add_device(device).await? {
            Added::Posted => Ok(Ok(())),
            Added::NotAdded(not_added) => Ok(Err(not_added)),
            Added::Unanswered(error) => Err(error),
            // A person asked: told the machine's word, to ask again, and
            // nothing of the add is left to be posted by itself later.
            Added::Passing(refusal) => {
                self.step(|step| step.withdraw()).await?;
                Ok(Err(NotAdded::Refused(refusal)))
            }
        })
    }
}
