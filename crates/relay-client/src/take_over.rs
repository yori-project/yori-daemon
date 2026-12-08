//! Taking a connection to a relay over from a new network: the machine reaches
//! the relay again from where it is now, proves its key and the connection's
//! secret, and the relay hands the connection's place to the new transport
//! connection. Its holders keep the same [`Connection`] and events, and notice
//! nothing: the dials it had, the key it listens for and every number stay.

use super::open::{self, Opened};
use super::prove::{NotProved, PROVED_WITHIN, proven};
use super::tcp::TCP_PATIENCE;
use super::{Connection, Incoming, Now, Outward, RelayAt, Request};
use std::sync::atomic::Ordering;
use std::time::Duration;
use yori_net::relay::Why;
use yori_relay_protocol::frame::{Refused, ToRelay};
use yori_relay_protocol::handshake::exchange::TakingOver;

/// The longest a take-over of a connection to the relay at `at` takes
/// once the relay's addresses are known: its UDP's patience, then TCP's,
/// then the proof's. What a machine leaving its place waits for one under
/// way at most.
pub(super) fn most(at: &RelayAt) -> Duration {
    at.udp_patience + TCP_PATIENCE + PROVED_WITHIN
}

/// Why a connection wasn't taken over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotTakenOver {
    /// The relay couldn't be reached from here, or didn't answer: the
    /// connection is as it was.
    Unreached(String),
    /// The relay refused it. For [`Refused::NotTakenOver`] its place
    /// there is gone, and so is the connection: its events end.
    Refused(Refused),
    /// The connection is over already.
    Gone,
}

impl NotTakenOver {
    /// Whether the connection is over with it: its place at the relay is
    /// gone, or so is the connection already. Anything else leaves it as
    /// it was, for a later take-over.
    pub fn ends_connection(&self) -> bool {
        matches!(self, NotTakenOver::Gone | NotTakenOver::Refused(Refused::NotTakenOver))
    }
}

impl std::fmt::Display for NotTakenOver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotTakenOver::Unreached(why) => f.write_str(why),
            NotTakenOver::Refused(why) => write!(f, "the relay turned this machine away: {why}"),
            NotTakenOver::Gone => f.write_str("the connection to the relay is over"),
        }
    }
}

impl std::error::Error for NotTakenOver {}

impl Connection {
    /// Reach the relay again from where this machine is now, on the
    /// endpoint the connection first went out on, and take the
    /// connection's place there over. One take-over at a time, each with
    /// the secret the last that was taken was given, and numbered after
    /// every one before. One that comes to nothing leaves the connection
    /// going, for the next to take the place over: the relay may have
    /// handed it to a connection this machine never heard `Proved` on, and
    /// keeps it for a while. Cancel-safe: one
    /// given up is as one that came to nothing.
    pub async fn take_over(&self) -> Result<(), NotTakenOver> {
        let again = &self.shared.again;
        let outgoing = again.outgoing.lock().unwrap().clone();
        let outward = outgoing.as_ref().map_or(Outward::Own, Outward::On);
        let by = self.kept_until();
        self.take_over_on(open::open_by(&again.at, outward, &again.cached, Some(by))).await
    }

    /// [`Connection::take_over`], from `from` (a new socket's endpoint, and
    /// its send rule) in place of the one the connection first went out
    /// on. Later take-overs go out on whatever they are given: the one
    /// first went out on, or another of their own.
    pub async fn take_over_from(&self, from: &yori_net::relay::Outgoing) -> Result<(), NotTakenOver> {
        *self.shared.again.outgoing.lock().unwrap() = Some(from.clone());
        let again = &self.shared.again;
        self.take_over_on(open::open_by(&again.at, Outward::On(from), &again.cached, Some(self.kept_until()))).await
    }

    /// [`Connection::take_over`], on the transport connection `opening`
    /// opens.
    pub(super) async fn take_over_on(
        &self,
        opening: impl Future<Output = Result<Opened, Why>>,
    ) -> Result<(), NotTakenOver> {
        let _one = self.shared.taking_over.lock().await;
        if self.requests.is_closed() {
            return Err(NotTakenOver::Gone);
        }
        let secret = self.shared.now.lock().unwrap().secret;
        let number = self.shared.take_overs.fetch_add(1, Ordering::Relaxed) + 1;
        let again = &self.shared.again;
        let proving = async {
            let opened = opening.await.map_err(NotProved::unreached)?;
            proven(opened, &again.key, Some(TakingOver { secret, number }), &again.at.known_as()).await
        };
        // Past the place's deadline the relay no longer keeps it: no wait
        // of the attempt's goes on after it.
        let proved = tokio::time::timeout_at(self.kept_until(), proving)
            .await
            .unwrap_or_else(|_| Err(NotProved::broke("it gave the place up before this machine reached it again")));
        let (incoming, now) = match proved {
            Ok(reached) => reached,
            Err(NotProved { refused: Some(why), .. }) => {
                let failed = NotTakenOver::Refused(why);
                let then = if failed.ends_connection() { Request::End } else { Request::Unchanged };
                let _ = self.requests.send(then).await;
                return Err(failed);
            }
            Err(NotProved { why, .. }) => {
                let _ = self.requests.send(Request::Unchanged).await;
                return Err(NotTakenOver::Unreached(again.at.failed(why).to_string()));
            }
        };
        self.move_to(incoming, now).await
    }

    /// Reach the relay through `now` from here on, reading `incoming`:
    /// the transport connection that took this one's place over, which
    /// tells the relay it holds the secret it was given. Nothing changes
    /// until the reader can be told at once, so a take-over given up
    /// meanwhile (this future dropped) leaves the connection as it was.
    pub(super) async fn move_to(&self, incoming: Incoming, now: Now) -> Result<(), NotTakenOver> {
        let reader = self.requests.reserve().await.map_err(|_| NotTakenOver::Gone)?;
        now.sender.control(ToRelay::HoldsSecret);
        let replaced = std::mem::replace(&mut *self.shared.now.lock().unwrap(), now);
        reader.send(Request::Read(Box::new(incoming)));
        // Nothing more of the transport connection it replaced leaves: over TCP
        // a reset, not an orderly close.
        replaced.cut();
        Ok(())
    }
}
