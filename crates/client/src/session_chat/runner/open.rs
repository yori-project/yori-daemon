//! Opening the session's chat: the machine takes
//! the chat this home made, whose id begins with the session's `next`,
//! or another was opened first. Only `Done` (or a status showing this
//! home's chat as the session's) makes the chat opened; until then it is
//! stillborn if it goes ([`crate::session_chat::work::look`]).

use super::pacing::Kind;
use super::{Runner, Stop};
use crate::Error;
use crate::chat::Refusal;
use crate::session_chat::status::Standing;

impl Runner {
    /// Asks the machine to open `chat`, which this home made: the status
    /// that comes next says which chat is the session's.
    pub(super) async fn open(&mut self, chat: Vec<u8>, public_state: Vec<u8>) -> Result<(), Stop> {
        if !self.may_ask(Kind::Open) {
            return Ok(());
        }
        let session = self.place.session.clone();
        let answer = self.core.open_chat(&session, public_state).await;
        self.heard(Kind::Open, &answer);
        match answer {
            Ok(Ok(())) => self.step(move |step| step.opened(&chat)).await,
            // `AlreadyOpen` deletes nothing: the open held may be this
            // home's own whose `Done` was lost, and the next status says.
            // `NotNext`: the next status names the `next` to open with.
            // Not kept, it is asked again once the machine says so.
            Ok(Err(Refusal::AlreadyOpen | Refusal::NotNext | Refusal::NotKept | Refusal::Restarting))
            | Err(Error::Disconnected) => Ok(()),
            Ok(Err(Refusal::Waits(why))) => self.stand(self.waits(why)).await,
            // Only an owner's device opens a session's chat: this home's is
            // stillborn, and it waits for one.
            Ok(Err(Refusal::OwnersOnly)) => {
                self.step(|step| step.discard()).await?;
                self.unopened = true;
                self.stand(Standing::Unopened).await
            }
            Ok(Err(refusal)) => self.end_refused(refusal).await,
            Err(error) => self.end_failed(error),
        }
    }
}
