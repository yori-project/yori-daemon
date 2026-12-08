//! A listener's connection to its relay, taken over on its one socket
//! ([`super::TakesOver`]): the socket it listens and tells its peers on, by
//! that socket's pair filter.

use super::{TakesOver, Why};
use crate::relay::direct::pair_filter::PairFilter;
use crate::relay::{Link, TakeOver};
use futures_util::future::BoxFuture;
use std::sync::Arc;
use tokio::time::Instant;

/// A connection to a relay taken over on the socket it went out on, by
/// that socket's pair filter: from where the system sends to the relay,
/// once the send rule holds for that pair.
pub(crate) struct OwnSocket {
    pub link: Arc<dyn Link>,
    pub filter: Arc<PairFilter>,
    /// Where the relay is.
    pub relay: Vec<std::net::IpAddr>,
}

impl OwnSocket {
    /// Take the connection over, once a look finds the send rule holding
    /// for a pair toward the relay; while it fails for every one, nothing
    /// goes toward it.
    async fn taken_over_here(&self) -> Result<(), TakeOver> {
        if !self.filter.evaluate(&self.relay).await {
            return Err(TakeOver::NoSocket("no way to the relay from here holds the send rule".into()));
        }
        self.link.take_over().await
    }
}

impl TakesOver for OwnSocket {
    fn take_over(&self, _: Why) -> BoxFuture<'_, Result<(), TakeOver>> {
        Box::pin(self.taken_over_here())
    }

    fn try_again(&self) -> BoxFuture<'_, Result<(), TakeOver>> {
        Box::pin(self.taken_over_here())
    }

    fn kept_until(&self) -> Instant {
        self.link.kept_until()
    }
}
