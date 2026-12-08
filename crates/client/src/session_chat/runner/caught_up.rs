//! When a client is up to date with the session's machine: the machine says, as
//! it begins a watch, the newest item it holds for this device (`held`), and
//! the client has caught up once it has taken through it, or once the machine
//! says nothing more is held for it at all (the device fell behind, or the
//! chat is gone), and it has said where this home stands.

use super::pacing::Kind;
use super::{Runner, Stop};
use crate::Error;
use crate::chat::{self, Post, Posted, Refusal, Standing as ToldStanding};
use crate::session_chat::events::ChatEvent;

impl Runner {
    /// The machine watches, again after it was away: the chat as it is,
    /// and the newest item that waits for this home there. What another
    /// client of the home kept meanwhile is told first; what was refused
    /// as passing may be asked again, a `ChatAgain` lost with the last
    /// connection among it.
    pub(super) async fn on_watching(&mut self, status: chat::Status, held: u64) -> Result<(), Stop> {
        self.waited = Some(held);
        self.pacing.again();
        self.untold.back();
        self.tell_kept();
        self.on_status(status).await
    }

    /// The item of order `order` was taken.
    pub(super) fn taken_through(&mut self, order: u64) {
        if self.waited.is_some_and(|held| order >= held) {
            self.waited = Some(0);
        }
    }

    /// `status` says nothing more is held for this home: what waited
    /// won't come, so it waits for nothing.
    pub(super) fn held_no_more(&mut self, status: &chat::Status) {
        if self.waited.is_some() && nothing_more_held(status) {
            self.waited = Some(0);
        }
    }

    /// Tells the caller this home is up to date once it has taken what
    /// waited for it and said where it stands; first, what it sealed and
    /// never saw ordered is posted again.
    pub(super) async fn up_to_date(&mut self) -> Result<(), Stop> {
        if self.waited != Some(0) || self.status_told.is_none() {
            return Ok(());
        }
        self.waited = None;
        self.post_again().await?;
        self.tell(ChatEvent::UpToDate)
    }

    /// Posts again each message this home sealed and hasn't seen ordered:
    /// its client stopped before it was posted or answered, or this one
    /// never heard back. Up to date, this home took everything the machine
    /// held for it when it answered, so one the machine took was taken
    /// moments ago, and the machine answers with the place it gave it
    /// (it remembers what it took lately): held once, kept once. One it
    /// refuses, or that isn't answered, stays as it is: set aside, posted
    /// again the next time or kept as not sent once the chat moves past
    /// its epoch; or, its chat's state gone meanwhile, kept as maybe not
    /// sent. One a running client of the home sealed is that one's.
    pub(super) async fn post_again(&mut self) -> Result<(), Stop> {
        if !self.may_ask(Kind::Post) {
            return Ok(());
        }
        let to_post = self.step(|step| step.settle_unordered()).await?;
        self.tell_kept();
        for in_flight in to_post {
            let session = self.place.session.clone();
            let heard = self.core.post_chat(&session, Post::ToChat(in_flight.ciphertext().to_vec())).await;
            self.heard(Kind::Post, &heard);
            if let Some(posted) = posted_again(&heard) {
                self.step(move |step| step.ordered(&in_flight, posted)).await?;
                self.tell_kept();
            }
            // The rest waits for the machine's word too.
            if refused_as_passing(&heard) {
                return Ok(());
            }
        }
        Ok(())
    }
}

/// Where the machine's answer to a message posted again shows it put it.
/// A refusal shows nothing: the machine answers a message it took with
/// its place before it checks anything else, but it remembers only the
/// last 256 a chat took, and one taken before them is refused (its epoch
/// past, or its poster out of the chat) though it was taken. Nor does no
/// answer.
fn posted_again(heard: &Result<Result<Posted, Refusal>, Error>) -> Option<Posted> {
    match heard {
        Ok(Ok(posted)) => Some(*posted),
        Ok(Err(_)) | Err(_) => None,
    }
}

/// Whether the machine refused a post as passing (`NotKept`, `Restarting`,
/// `Waits`): the
/// rest of a batch waits for its word, as this one does.
pub(super) fn refused_as_passing<T>(heard: &Result<Result<T, Refusal>, Error>) -> bool {
    matches!(heard, Ok(Err(Refusal::NotKept | Refusal::Restarting | Refusal::Waits(_))))
}

/// Whether the machine holds nothing more for this device: the session
/// has no chat (it was deleted, or never opened), or the device fell
/// behind (nothing more is held for one behind).
fn nothing_more_held(status: &chat::Status) -> bool {
    status.open().is_none_or(|info| info.you == ToldStanding::Behind)
}

#[cfg(test)]
mod tests {
    use super::{nothing_more_held, posted_again};
    use crate::Error;
    use crate::chat::{Info, Now, Posted, Refusal, Standing, Status};

    fn status(you: Option<Standing>) -> Status {
        let info = |you| Info {
            id: vec![1],
            epoch: 3,
            devices: vec![[1; 32]],
            waiting: vec![],
            held_back: vec![],
            you,
            roles: vec![],
            unread: 0,
        };
        let open = |you| Now::Open { relay: vec![], info: info(you) };
        Status { chat: you.map_or(Now::None { relay: vec![], next: [2; 16] }, open) }
    }

    #[test]
    fn a_device_behind_or_a_chat_gone_waits_for_nothing_more() {
        assert!(nothing_more_held(&status(Some(Standing::Behind))));
        assert!(nothing_more_held(&status(None)));
        assert!(!nothing_more_held(&status(Some(Standing::Inside))));
        assert!(!nothing_more_held(&status(Some(Standing::Outside { key_packages: 2 }))));
    }

    #[test]
    fn a_message_posted_again_is_known_taken_only_by_its_place_and_never_known_untaken_by_a_refusal() {
        let posted = Posted { order: 9, at: 10 };
        assert_eq!(posted_again(&Ok(Ok(posted))), Some(posted));
        for refusal in [Refusal::StaleEpoch(4), Refusal::NotInChat([1; 32]), Refusal::NoChat] {
            assert_eq!(posted_again(&Ok(Err(refusal))), None);
        }
        assert_eq!(posted_again(&Err(Error::Disconnected)), None);
    }
}
