//! How a place's follower takes its connection to the relay over
//! ([`super::super::follow`]): from its socket for the address the system
//! reaches the relay from now, and from a fresh socket for a relay
//! that stopped answering.

use super::Place;
use crate::relay::TakeOver;
use crate::relay::follow::{TakesOver, Why};
use std::sync::{Arc, Weak};

/// A place's connection to its relay, taken over from its socket for the
/// address the system reaches the relay from now
/// ([`Place::take_over_from_here`]). Held weakly: the place holds what
/// holds this.
pub(super) struct NewSocket(pub(super) Weak<Place>);

impl NewSocket {
    fn place(&self) -> Result<Arc<Place>, TakeOver> {
        self.0.upgrade().ok_or_else(|| TakeOver::Gone("the place is left".into()))
    }
}

impl TakesOver for NewSocket {
    fn take_over(&self, why: Why) -> futures_util::future::BoxFuture<'_, Result<(), TakeOver>> {
        Box::pin(async move {
            let place = self.place()?;
            match why {
                Why::Moved => place.take_over_from_here().await,
                Why::Unanswered => place.take_over_from_fresh().await,
            }
        })
    }

    fn try_again(&self) -> futures_util::future::BoxFuture<'_, Result<(), TakeOver>> {
        Box::pin(async move { self.place()?.take_over_from_here().await })
    }

    fn kept_until(&self) -> tokio::time::Instant {
        // A place that is gone keeps nothing: no attempt starts for it.
        let link = self.0.upgrade().and_then(|place| place.link());
        link.map_or_else(tokio::time::Instant::now, |link| link.kept_until())
    }
}
