//! Where this home stands in the chat: said to the
//! caller as it changes, and what a standing asks of the machine (key
//! packages given, a report that this home can't follow the chat).

use super::pacing::Kind;
use super::{Runner, Stop};
use crate::Error;
use crate::chat::{self, CannotFollow, Refusal, WhyWaits};
use crate::session_chat::events::ChatEvent;
use crate::session_chat::status::{ChatStatus, Standing};

impl Runner {
    /// Tells the machine this home can't follow the chat `chat`, as `why`
    /// says, at `epoch`: it asks the chat to remove this home as one
    /// behind, and it is let in again. Not answered, not kept, or refused
    /// while the machine restarts, it is told again at the next look it
    /// may be. A `Commit` report the machine knows no commit for is told
    /// again at once as `Missed`, as the machine then takes it.
    pub(super) async fn cannot_follow(&mut self, chat: &[u8], epoch: u64, why: CannotFollow) -> Result<Standing, Stop> {
        // It can't follow the chat whatever the machine answers: behind,
        // and told again until the machine takes it so.
        if !self.may_ask(Kind::Report) {
            return Ok(Standing::Behind);
        }
        let session = self.place.session.clone();
        let answer = self.core.chat_cannot_follow(&session, chat, (epoch, why)).await;
        self.heard(Kind::Report, &answer);
        match answer {
            Ok(Err(Refusal::CommitUnknown)) if why == CannotFollow::Commit => {
                self.step(|step| step.report_as_missed()).await?;
                Box::pin(self.cannot_follow(chat, epoch, CannotFollow::Missed)).await
            }
            Ok(Err(Refusal::Waits(why))) => Ok(self.waits(why)),
            Ok(_) | Err(Error::Disconnected) => Ok(Standing::Behind),
            Err(error) => self.end_failed(error).map(|()| Standing::Behind),
        }
    }

    pub(super) async fn give(&mut self, packages: Vec<Vec<u8>>) -> Result<Standing, Stop> {
        if !self.may_ask(Kind::KeyPackages) {
            return Ok(Standing::Waiting);
        }
        let session = self.place.session.clone();
        let answer = self.core.give_chat_key_packages(&session, packages).await;
        self.heard(Kind::KeyPackages, &answer);
        match answer {
            Ok(Ok(()) | Err(Refusal::NotKept | Refusal::Restarting)) | Err(Error::Disconnected) => {
                Ok(Standing::Waiting)
            }
            Ok(Err(Refusal::Waits(why))) => Ok(self.waits(why)),
            Ok(Err(refusal)) => self.end_refused(refusal).await.map(|()| Standing::Waiting),
            Err(error) => self.end_failed(error).map(|()| Standing::Waiting),
        }
    }

    /// Says where this home stands and who is in the chat, when either
    /// changed.
    pub(super) async fn stand(&mut self, standing: Standing) -> Result<(), Stop> {
        self.standing = Some(standing);
        let info = self.told.as_ref().and_then(chat::Status::open).cloned();
        let told_chat = info.as_ref().map(|info| info.id.clone());
        let waiting = info.as_ref().map(|info| info.waiting.clone()).unwrap_or_default();
        let (restarted, adding) =
            self.step(move |step| Ok((step.restarted(told_chat.as_deref())?, step.adding(&waiting)?))).await?;
        let status = match info {
            Some(info) => ChatStatus {
                standing,
                devices: info.devices,
                waiting: info.waiting,
                held_back: info.held_back,
                restarted,
                roles: info.roles,
                unread: info.unread,
                adding,
            },
            None => ChatStatus { standing, restarted, ..ChatStatus::none() },
        };
        if self.status_told.as_ref() == Some(&status) {
            return Ok(());
        }
        self.status_told = Some(status.clone());
        self.tell(ChatEvent::Status(status))
    }

    /// Where this home stands while the machine refused a request as its
    /// chat waits, for `why`: as long as the status it told says, if it
    /// waits so, which a status says again as it comes.
    pub(super) fn waits(&self, why: WhyWaits) -> Standing {
        let waited = match self.told.as_ref().map(|told| &told.chat) {
            Some(chat::Now::Waits { why: told, waited }) if *told == why => *waited,
            _ => 0,
        };
        Standing::MachineWaits { why, waited }
    }
}
