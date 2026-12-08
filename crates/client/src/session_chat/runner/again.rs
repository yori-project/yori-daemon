//! Asking the session's machine again what it refused as passing: a kind of
//! request refused `NotKept` waits for the machine's word that it may be asked
//! again (`ChatAgain`), or for the next connection, and is then asked again as
//! [`super::pacing`] allows. This paces what the machine told the runner to
//! retry; it never guesses when.

use super::pacing::{Kind, May};
use super::{Runner, Stop};
use crate::Error;
use crate::chat::Refusal;
use std::time::Instant;

impl Runner {
    /// The machine says what was refused may be asked again: the runner
    /// looks again, asking what it may now.
    pub(super) async fn on_again(&mut self) -> Result<(), Stop> {
        self.pacing.again();
        if let Some((chat, order)) = self.taken_unsaid.take() {
            self.say_taken(chat, order).await;
        }
        self.look_again().await
    }

    /// A kind the machine said may be asked again may be now.
    pub(super) async fn retry_due(&mut self) -> Result<(), Stop> {
        self.retry_at = None;
        self.look_again().await
    }

    /// Whether `kind` may be asked now: if not yet, but once some time
    /// passed, the runner looks again then.
    pub(super) fn may_ask(&mut self, kind: Kind) -> bool {
        match self.pacing.may(kind, Instant::now()) {
            May::Ask => true,
            May::NotYet => false,
            May::From(at) => {
                self.retry_at = Some(self.retry_at.map_or(at, |soonest| soonest.min(at)));
                false
            }
        }
    }

    /// What the machine answered a request of `kind`, asked just now:
    /// `NotKept`, `MachineFull` and `Restarting` pace the kind (and
    /// `Restarting` has the caller told the machine is away, as it hands
    /// over); any other answer starts its pace over. One not answered
    /// changes nothing: it is asked again on the next connection.
    pub(super) fn heard<T>(&mut self, kind: Kind, answer: &Result<Result<T, Refusal>, Error>) {
        match answer {
            Ok(Err(Refusal::NotKept | Refusal::MachineFull(_))) => self.pacing.refused(kind, Instant::now()),
            Ok(Err(Refusal::Restarting)) => {
                self.pacing.refused(kind, Instant::now());
                self.away_untold = true;
            }
            Ok(_) => self.pacing.answered(kind),
            Err(_) => {}
        }
    }

    /// The machine said it is handing over: the caller is told it is away,
    /// and told where this home stands again once it answers again.
    pub(super) fn tell_away_if_due(&mut self) -> Result<(), Stop> {
        if !std::mem::take(&mut self.away_untold) {
            return Ok(());
        }
        self.status_told = None;
        self.tell(crate::session_chat::events::ChatEvent::Away)
    }
}

/// Once `at` has come (never, with none).
pub(super) async fn until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
        None => std::future::pending().await,
    }
}
